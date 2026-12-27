//! Programs of the person that Eva runs at fixed points of her work, and one that writes the line
//! below the input. They stand in Eva's own settings file and never in a project, because a project
//! can come from somebody else. Each gets what happened as JSON on its input.

use crate::chat::commands::shell::{start, stop};
use crate::full_access::{keep_part, unset_part};
use crate::settings_cmd::settings_path;
use eva_harness::HarnessEvent;
use eva_tui::Status;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use toml_edit::value;

const SECTION: &str = "programs";
/// Their names, and when they run.
pub(crate) const POINTS: [(&str, &str); 4] = [
    ("programs.before_step", "Before each step. Exit code 2 stops the step, and Eva reads why"),
    ("programs.after_step", "After each step, for example to format a changed file"),
    ("programs.when_done", "When an answer is complete"),
    ("programs.status_line", "Its first line stands below the input"),
];
/// A step that this code comes back for does not run.
const STOPS: i32 = 2;
const LONGEST: Duration = Duration::from_secs(60);
const LONGEST_LINE: Duration = Duration::from_secs(5);
/// The line is asked for again after this time, because it can show something else than Eva.
const AGAIN: Duration = Duration::from_secs(10);
/// More of an output is not read.
const MOST: u64 = 16 * 1024;

pub(crate) fn is_ours(name: &str) -> bool {
    POINTS.iter().any(|(known, _)| *known == name)
}

fn key(name: &str) -> &str {
    name.trim_start_matches("programs.")
}

/// `eva settings set programs...`
pub(crate) fn set(name: &str, line: &str) -> Result<String, String> {
    let line = line.trim();
    if line.is_empty() {
        return Err(format!("{name} wants a command."));
    }
    keep_part(SECTION, |part| part[key(name)] = value(line)).map(|()| line.to_string())
}

pub(crate) fn unset(name: &str) -> Result<bool, String> {
    unset_part(SECTION, key(name))
}

/// Each point, and the command that the person set for it.
pub(crate) fn all() -> Vec<(&'static str, Option<String>)> {
    let file: Option<toml::Table> = std::fs::read_to_string(settings_path()).ok().and_then(|text| text.parse().ok());
    let part = file.as_ref().and_then(|file| file.get(SECTION)?.as_table());
    let line = |name: &str| Some(part?.get(key(name))?.as_str()?.trim().to_string()).filter(|line| !line.is_empty());
    POINTS.iter().map(|(name, _)| (*name, line(name))).collect()
}

struct Ended {
    code: Option<i32>,
    said: String,
    wrong: String,
}

/// Run one of them and wait for it.
fn run(line: &str, folder: &Path, input: &Value, longest: Duration) -> Result<Ended, String> {
    let mut child = start(line, folder, Stdio::piped()).map_err(|e| format!("it could not be started: {e}"))?;
    if let Some(mut pipe) = child.stdin.take() {
        let text = format!("{input}\n");
        // A program that does not read may fill the pipe.
        std::thread::spawn(move || drop(pipe.write_all(text.as_bytes())));
    }
    let read = |pipe: Option<Box<dyn Read + Send>>| {
        let (tell, text) = channel();
        std::thread::spawn(move || {
            let (mut bytes, mut rest) = (Vec::new(), pipe);
            if let Some(pipe) = rest.as_mut() {
                let _ = pipe.by_ref().take(MOST).read_to_end(&mut bytes);
                let _ = std::io::copy(pipe, &mut std::io::sink());
            }
            tell.send(String::from_utf8_lossy(&bytes).trim().to_string())
        });
        text
    };
    let said = read(child.stdout.take().map(|pipe| Box::new(pipe) as _));
    let wrong = read(child.stderr.take().map(|pipe| Box::new(pipe) as _));
    let since = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if since.elapsed() > longest => {
                stop(&mut child);
                let _ = child.wait();
                return Err(format!("it was not done after {} seconds", longest.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return Err(e.to_string()),
        }
    };
    // Something it left behind can keep the output open for ever.
    let text = |from: std::sync::mpsc::Receiver<String>| from.recv_timeout(Duration::from_millis(500)).unwrap_or_default();
    Ok(Ended { code: status.code(), said: text(said), wrong: text(wrong) })
}

/// The programs that run while Eva works in one folder.
#[derive(Clone, Default)]
pub(crate) struct Programs {
    folder: PathBuf,
    before: Option<String>,
    after: Option<String>,
    done: Option<String>,
}

impl Programs {
    pub(crate) fn here(folder: &Path) -> Self {
        let mut all = all().into_iter().map(|(_, line)| line);
        let mut next = || all.next().flatten();
        Self { folder: folder.to_path_buf(), before: next(), after: next(), done: next() }
    }

    /// Why this step does not run. A guard that is broken lets nothing through.
    pub(crate) fn before(&self, tool: &str, arguments: &Value) -> Option<String> {
        let line = self.before.as_ref()?;
        let input = json!({"event": "before_step", "tool": tool, "arguments": arguments, "folder": self.folder});
        match run(line, &self.folder, &input, LONGEST) {
            Ok(ended) if ended.code == Some(STOPS) => {
                let why = if ended.wrong.is_empty() { ended.said } else { ended.wrong };
                Some(format!("The person's own check (programs.before_step) stopped this step. {why}").trim_end().to_string())
            }
            Ok(_) => None,
            Err(why) => Some(format!("The person's own check (programs.before_step) did not work, so this step did not run: {why}")),
        }
    }

    /// What Eva told about her work.
    pub(crate) fn hears(&self, event: &HarnessEvent) {
        let (line, input) = match event {
            HarnessEvent::ToolFinished { name, ok, summary, change, .. } => (
                &self.after,
                json!({"event": "after_step", "tool": name, "ok": ok, "summary": summary, "file": change.as_ref().map(|change| &change.path), "folder": self.folder}),
            ),
            HarnessEvent::TurnFinished { reason, steps } => (&self.done, json!({"event": "when_done", "reason": reason, "steps": steps, "folder": self.folder})),
            _ => return,
        };
        if let Some(line) = line {
            // It has no say in the work, so what goes wrong in it is its own matter.
            let _ = run(line, &self.folder, &input, LONGEST);
        }
    }
}

struct OwnLine {
    line: String,
    folder: PathBuf,
    state: Mutex<Shown>,
}

#[derive(Default)]
struct Shown {
    text: String,
    of: Option<Value>,
    asked: Option<Instant>,
    running: bool,
}

fn told(status: &Status) -> Value {
    json!({
        "event": "status_line", "mode": status.mode, "asks_nothing": status.all_allowed, "model": status.model, "effort": status.effort,
        "folder": status.folder, "branch": status.branch, "context_percent": status.context.as_ref().map(|context| context.percent),
        "cost": status.cost, "tokens_read": status.tokens.map(|tokens| tokens.0), "tokens_written": status.tokens.map(|tokens| tokens.1),
        "helpers": status.helpers,
    })
}

/// The line of the person's own program. The program runs beside the screen, so this is what it
/// wrote last. `None` when there is no such program.
pub(crate) fn status_line(status: &Status) -> Option<String> {
    static OWN: OnceLock<Option<Arc<OwnLine>>> = OnceLock::new();
    let own = OWN.get_or_init(|| {
        let line = all().pop()?.1?;
        Some(Arc::new(OwnLine { line, folder: std::env::current_dir().ok()?, state: Mutex::default() }))
    });
    own.as_ref().map(|own| own.now(told(status)))
}

impl OwnLine {
    fn now(self: &Arc<Self>, told: Value) -> String {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let old = state.of.as_ref() != Some(&told) || state.asked.is_none_or(|asked| asked.elapsed() > AGAIN);
        if old && !state.running {
            (state.running, state.asked, state.of) = (true, Some(Instant::now()), Some(told.clone()));
            let own = Arc::clone(self);
            std::thread::spawn(move || {
                let text = match run(&own.line, &own.folder, &told, LONGEST_LINE) {
                    Ok(ended) => eva_tui::clean(ended.said.lines().next().unwrap_or("")).to_string(),
                    Err(why) => format!("programs.status_line: {why}"),
                };
                let mut state = own.state.lock().unwrap_or_else(|e| e.into_inner());
                (state.text, state.running) = (text, false);
            });
        }
        state.text.clone()
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn programs(folder: &Path, before: &str) -> Programs {
        Programs { folder: folder.into(), before: Some(before.into()), after: Some("cat > after.json".into()), done: Some("cat > done.json".into()) }
    }

    #[test]
    fn a_program_before_a_step_can_stop_it_and_the_others_hear_what_happened() {
        let folder = tempfile::tempdir().unwrap();
        let guard = programs(folder.path(), "grep -q secret && { echo 'not that file' >&2; exit 2; }; exit 0");
        assert_eq!(guard.before("read_file", &json!({"path": "notes.md"})), None);
        let why = guard.before("read_file", &json!({"path": "secret.md"})).unwrap();
        assert!(why.contains("programs.before_step") && why.ends_with("not that file"), "{why}");
        assert_eq!(Programs::default().before("read_file", &json!({})), None);

        let change = eva_harness::Change { path: "src/a.rs".into(), ..Default::default() };
        guard.hears(&HarnessEvent::ToolFinished { tool_call_id: "1".into(), name: "edit_file".into(), ok: true, summary: "Changed".into(), code: None, change: Some(change) });
        guard.hears(&HarnessEvent::TurnFinished { reason: eva_harness::StopReason::Completed, steps: 2 });
        let read = |name: &str| serde_json::from_str::<Value>(&std::fs::read_to_string(folder.path().join(name)).unwrap()).unwrap();
        assert_eq!((&read("after.json")["file"], &read("done.json")["steps"]), (&json!("src/a.rs"), &json!(2)));
    }

    #[test]
    fn a_program_that_hangs_is_stopped_and_its_step_does_not_run() {
        let folder = tempfile::tempdir().unwrap();
        let since = Instant::now();
        assert!(run("sleep 30", folder.path(), &json!({}), Duration::from_millis(100)).is_err() && since.elapsed() < Duration::from_secs(10));
        let gone = programs(&folder.path().join("gone"), "true");
        assert!(gone.before("run_command", &json!({})).unwrap().contains("did not work"));
    }

    #[test]
    fn the_own_line_is_the_first_one_and_comes_without_waiting() {
        let folder = tempfile::tempdir().unwrap();
        let line = "read -r all; printf '\\033[31mhello\\033[0m\\nsecond\\n'".to_string();
        let own = Arc::new(OwnLine { line, folder: folder.path().into(), state: Mutex::default() });
        assert_eq!(own.now(json!({"model": "a"})), "");
        let since = Instant::now();
        while own.now(json!({"model": "a"})).is_empty() && since.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(own.now(json!({"model": "a"})), "hello");
    }
}
