//! Messages typed before, kept for each folder.

use crate::editor::{folded, Folds};
use crate::Message;
use serde_json::{json, Value};
use std::borrow::Cow;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const KEEP: usize = 200;
/// A longer message is there again until the program ends, but is not written down.
const LONGEST: usize = 1_000_000;

/// A message typed before.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Past {
    pub text: String,
    /// It begins like a command, but that was pasted.
    pub plain: bool,
    /// Long pasted parts.
    pub folds: Folds,
}

impl From<String> for Past {
    fn from(text: String) -> Self {
        Self { text, ..Self::default() }
    }
}

impl From<&str> for Past {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

impl From<&Message> for Past {
    fn from(message: &Message) -> Self {
        Self { text: message.text.clone(), plain: message.plain, folds: message.folds.clone() }
    }
}

impl Past {
    pub(crate) fn shown(&self) -> Cow<'_, str> {
        folded(&self.text, &self.folds)
    }

    /// One line of the file. Without anything special it is only the text, as in older versions.
    fn to_json(&self) -> Value {
        if !self.plain && self.folds.is_empty() {
            return self.text.as_str().into();
        }
        json!({ "text": self.text, "pasted": self.plain, "folds": self.folds })
    }

    fn of_json(line: &str) -> Option<Self> {
        match serde_json::from_str(line).ok()? {
            Value::String(text) => Some(text.into()),
            row => Some(Self {
                text: row["text"].as_str()?.to_string(),
                plain: row["pasted"] == true,
                folds: serde_json::from_value(row["folds"].clone()).unwrap_or_default(),
            }),
        }
    }
}

/// One small file for each folder a person chats from.
#[derive(Clone, Debug)]
pub struct History {
    file: Option<PathBuf>,
}

impl History {
    /// History under `dir` for the folder `place`.
    pub fn for_folder(dir: &Path, place: &str) -> Self {
        // FNV-1a: only a stable file name is needed, and the folder itself stays out of it.
        let name = place.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        });
        Self { file: Some(dir.join(format!("{name:016x}.jsonl"))) }
    }

    /// Remember nothing.
    pub fn off() -> Self {
        Self { file: None }
    }

    /// Oldest first.
    pub fn load(&self) -> Vec<String> {
        self.load_all().into_iter().map(|past| past.text).collect()
    }

    /// The same with what is known about each message.
    pub fn load_all(&self) -> Vec<Past> {
        let Some(text) = self.file.as_ref().and_then(|f| fs::read_to_string(f).ok()) else {
            return Vec::new();
        };
        let mut lines: Vec<Past> = text.lines().filter_map(Past::of_json).collect();
        lines.drain(..lines.len().saturating_sub(KEEP));
        lines
    }

    /// Add one message. As in a shell, one that starts with a space is not kept.
    pub fn add(&self, message: impl Into<Past>) -> io::Result<()> {
        let Some(file) = &self.file else { return Ok(()) };
        let message = message.into();
        if message.text.starts_with(' ') || message.text.trim().is_empty() || message.text.len() > LONGEST {
            return Ok(());
        }
        let mut lines = self.load_all();
        if lines.last().is_some_and(|last| last.text == message.text) {
            return Ok(());
        }
        if let Some(dir) = file.parent() {
            fs::create_dir_all(dir)?;
        }
        lines.push(message);
        let rewrite = lines.len() > KEEP;
        let kept = if rewrite { &lines[lines.len() - KEEP / 2..] } else { &lines[lines.len() - 1..] };
        let mut options = OpenOptions::new();
        options.create(true).write(true).append(!rewrite).truncate(rewrite);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut out = options.open(file)?;
        for line in kept {
            writeln!(out, "{}", line.to_json())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pasted_message_comes_back_as_one() {
        let dir = tempfile::tempdir().unwrap();
        let history = History::for_folder(dir.path(), "/home/user/demo-repo");
        let pasted = Past { text: "!x\nsee: long".into(), plain: true, folds: vec![(8, 12)] };
        history.add("one").unwrap();
        history.add(pasted.clone()).unwrap();
        history.add("x".repeat(LONGEST + 1)).unwrap();
        assert_eq!(history.load_all(), [Past::from("one"), pasted]);
        assert_eq!(history.load(), ["one", "!x\nsee: long"]);
    }

    #[test]
    fn each_folder_keeps_its_own_messages() {
        let dir = tempfile::tempdir().unwrap();
        let a = History::for_folder(dir.path(), "/home/user/demo-repo");
        let b = History::for_folder(dir.path(), "/home/user/other");
        a.add("one\ntwo").unwrap();
        a.add("three").unwrap();
        a.add("three").unwrap();
        a.add(" private").unwrap();
        b.add("elsewhere").unwrap();
        assert_eq!(a.load(), ["one\ntwo", "three"]);
        assert_eq!(b.load(), ["elsewhere"]);
        for n in 0..300 {
            a.add(format!("m{n}")).unwrap();
        }
        assert!(a.load().len() <= KEEP && a.load().last().unwrap() == "m299");
        #[cfg(unix)]
        for entry in fs::read_dir(dir.path()).unwrap().flatten() {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(entry.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
