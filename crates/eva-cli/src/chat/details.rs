//! What a step did, beyond its row: the lines it changed, what it was given and what came out.

use eva_harness::kept::KeptRow;
use eva_harness::{glance, Kept, LastChange, StepDetail};
use eva_tui::panels::ChangeRow;
use serde::Deserialize;
use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

/// The row of a change does not wait longer than this for its lines.
const SOON: Duration = Duration::from_millis(300);

/// Another program did the step, or its conversation is gone.
pub(crate) const ONLY_ITS_LINE: &str = "Only this line of the step was kept.";

/// All that is known about a step.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub(crate) struct Detail {
    pub(crate) label: String,
    /// The command, or what else the tool was given.
    pub(crate) input: String,
    pub(crate) output: String,
    pub(crate) rows: Vec<KeptRow>,
    /// Changed lines that were not kept.
    pub(crate) more: usize,
    /// Lines in the middle of the output that were not kept.
    pub(crate) cut: usize,
}

type Look = dyn Fn(&str) -> Result<Detail, String> + Send + Sync;
type LookAtChange = dyn Fn() -> Option<LastChange> + Send + Sync;

/// Where the steps of a conversation can be looked up by their id.
#[derive(Clone)]
pub(crate) struct Details {
    look: Arc<Look>,
    /// The file of the conversation, when it lies here.
    file: Option<PathBuf>,
    change: Arc<LookAtChange>,
    before: Arc<Mutex<Before>>,
}

/// The change that was there before this turn. Another program can answer in the same chat, and what
/// Eva saw of an older change says nothing about its files.
#[derive(Default)]
struct Before {
    /// Counts the looks, so that a late one is not taken for the newest.
    look: u64,
    /// `None` until it is known.
    id: Option<Option<String>>,
}

impl fmt::Debug for Details {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Details")
    }
}

impl Details {
    pub(crate) fn new(look: impl Fn(&str) -> Result<Detail, String> + Send + Sync + 'static) -> Self {
        Self { look: Arc::new(look), file: None, change: Arc::new(|| None), before: Arc::default() }
    }

    /// Where the last change of files of this conversation can be looked up.
    pub(crate) fn with_change(self, change: impl Fn() -> Option<LastChange> + Send + Sync + 'static) -> Self {
        let with = Self { change: Arc::new(change), ..self };
        with.begin();
        with
    }

    /// A turn begins: remember which change is the last one now.
    pub(crate) fn begin(&self) {
        let (change, before) = (Arc::clone(&self.change), Arc::clone(&self.before));
        let look = {
            let mut now = before.lock().unwrap_or_else(|e| e.into_inner());
            *now = Before { look: now.look + 1, id: None };
            now.look
        };
        let _ = std::thread::Builder::new().name("change".into()).spawn(move || {
            let id = change().map(|change| change.id);
            let mut now = before.lock().unwrap_or_else(|e| e.into_inner());
            if now.look == look {
                now.id = Some(id);
            }
        });
    }

    /// The steps of the conversation in this file.
    pub(crate) fn of_file(file: PathBuf) -> Self {
        let at = file.clone();
        let here = Self { file: Some(file.clone()), ..Self::new(move |id| of_file(&file, id)) };
        here.with_change(move || Kept::beside(&at).last_change("", glance(&at)?.workspace?.as_ref(), false))
    }

    pub(crate) fn whole(&self, id: &str) -> Result<Detail, String> {
        (self.look)(id)
    }

    /// The lines of a change and how many are missing, when they are there soon enough. They are kept
    /// beside the conversation, so it is not read for them: it grows with every step.
    pub(crate) fn rows(&self, id: &str) -> Option<(Vec<ChangeRow>, usize)> {
        let (Self { look, file, .. }, id) = (self.clone(), id.to_string());
        let rows = move || match file {
            Some(file) => Kept::beside(&file).rows(&id),
            None => look(&id).ok().map(|detail| (detail.rows, detail.more)),
        };
        let (rows, more) = soon(rows)?.filter(|(rows, _)| !rows.is_empty())?;
        Some((changed(rows), more))
    }

    /// The change of this turn and what Eva saw of the tests, when that is known soon enough. It also
    /// holds the files that a command made. The page says the same.
    pub(crate) fn outcome(&self) -> Option<(LastChange, String)> {
        let look = Arc::clone(&self.change);
        let change = soon(move || look())??;
        let before = {
            let mut now = self.before.lock().unwrap_or_else(|e| e.into_inner());
            now.look += 1;
            now.id.replace(Some(change.id.clone()))?
        };
        if change.undone || before.as_ref() == Some(&change.id) {
            return None;
        }
        let tests = match change.tests.why.as_str() {
            _ if change.tests.passed => "tests passed".into(),
            "" => "not checked".into(),
            why => format!("not checked: {why}"),
        };
        Some((change, tests))
    }
}

#[cfg(feature = "full")]
/// The last change of files, as `eva-d` answers.
pub(crate) fn change_in(answer: &serde_json::Value) -> Option<LastChange> {
    LastChange::deserialize(answer.get("change")?).ok()
}

#[cfg(test)]
impl Details {
    /// Wait until the look of [`Self::begin`] is over.
    pub(crate) fn begun(&self) {
        while self.before.lock().unwrap().id.is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

fn soon<T: Send + 'static>(look: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (send, found) = channel();
    std::thread::Builder::new().name("step".into()).spawn(move || send.send(look())).ok()?;
    found.recv_timeout(SOON).ok()
}

pub(crate) fn changed(rows: Vec<KeptRow>) -> Vec<ChangeRow> {
    rows.into_iter().map(|row| ChangeRow { sign: row.sign, line: row.line, text: row.text }).collect()
}

fn of_file(file: &std::path::Path, id: &str) -> Result<Detail, String> {
    let step = StepDetail::of(file, id).map_err(|e| e.to_string())?.ok_or(ONLY_ITS_LINE)?;
    let input = eva_approvals::step_input(&step.tool, &step.arguments);
    Ok(Detail { label: String::new(), input, output: step.output, rows: step.rows, more: step.more, cut: step.cut })
}

/// How many lines of a change stand below its row at most. The person can set it.
pub(crate) fn diff_rows() -> usize {
    static ROWS: OnceLock<usize> = OnceLock::new();
    *ROWS.get_or_init(|| crate::terminal::Wishes::here().get("diff_rows").parse().unwrap_or(12))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_turn_says_only_what_eva_saw_of_its_own_change() {
        let now = Arc::new(Mutex::new(json!({"change": null})));
        let seen = Arc::clone(&now);
        let details = Details::new(|_| Err(String::new())).with_change(move || LastChange::deserialize(seen.lock().unwrap().get("change")?).ok());
        let put = |id: &str, tests: serde_json::Value| *now.lock().unwrap() = json!({"change": {"id": id, "files": [], "tests": tests}});
        details.begun();
        put("one", json!({"passed": true, "line": "cargo test"}));
        let tests = |details: &Details| details.outcome().map(|(_, tests)| tests);
        assert_eq!(tests(&details).as_deref(), Some("tests passed"));
        // Another program changed files in the next turn, and Eva's older change is still the last one.
        details.begin();
        details.begun();
        assert_eq!(tests(&details), None);
        put("two", json!({"passed": false, "why": "the tests failed"}));
        assert_eq!(tests(&details).as_deref(), Some("not checked: the tests failed"));
        assert_eq!(tests(&details), None, "the next turn has no change of its own");
    }

    #[test]
    fn the_lines_of_a_change_come_without_the_conversation() {
        let place = std::env::temp_dir().join(format!("eva-details-{}", std::process::id()));
        std::fs::create_dir_all(&place).unwrap();
        let (session, file) = (place.join("one.jsonl"), place.join("a.txt"));
        std::fs::write(&file, "one\n").unwrap();
        Kept::beside(&session).write(1, "c1", &file, "a.txt", "two\n").unwrap();
        // Reading the conversation would fail.
        std::fs::write(&session, "damaged").unwrap();
        let details = Details::of_file(session);
        assert!(details.whole("c1").is_err());
        let (rows, more) = details.rows("c1").unwrap();
        let rows: Vec<_> = rows.iter().map(|row| (row.sign, row.text.as_str())).collect();
        assert_eq!((rows, more), (vec![('-', "one"), ('+', "two")], 0));
        assert!(details.rows("c2").is_none());
        std::fs::remove_dir_all(place).unwrap();
    }
}
