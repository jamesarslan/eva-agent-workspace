//! Every line that a step would change in a file, for a question at a terminal.

use eva_harness::kept::{rows_before, KeptRow};
use eva_harness::Workspace;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

/// More rows than this are not sent. The question then shows the step in words, whole as ever.
const MOST: usize = 2_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShownChange {
    pub(crate) file: String,
    pub(crate) rows: Vec<KeptRow>,
}

impl ShownChange {
    /// `None` when the lines cannot be said beforehand, or not without a secret in them.
    pub(crate) fn before(tool: &str, arguments: &Value, folder: &Path, safe: impl Fn(&str) -> String) -> Option<Self> {
        let file = safe(arguments.get("path")?.as_str()?);
        let rows = rows_before(tool, arguments, &Workspace::new(folder).ok()?)?;
        if rows.is_empty() || rows.len() > MOST {
            return None;
        }
        Some(Self { file, rows: without_secrets(rows, safe)? })
    }

    /// Without what `safe` takes out. `None` when the lines are not the same ones then.
    pub(crate) fn scrubbed(self, safe: impl Fn(&str) -> String) -> Option<Self> {
        Some(Self { file: safe(&self.file), rows: without_secrets(self.rows, safe)? })
    }

    /// Write out every sign that a page or a terminal would hide.
    pub(crate) fn write_out(&mut self) {
        self.file = eva_approvals::visible_name(&self.file);
        for row in &mut self.rows {
            row.text = eva_approvals::visible(&row.text);
        }
    }
}

/// The rows, cleaned as one text: a secret can go over several lines. `None` when the clean text
/// has other lines than the rows.
pub(crate) fn without_secrets(mut rows: Vec<KeptRow>, safe: impl Fn(&str) -> String) -> Option<Vec<KeptRow>> {
    // What came and what went are two texts. A line of one can stand in the middle of the other.
    for sign in ['+', '-', ' '] {
        let of_kind = |row: &KeptRow| row.sign == sign || (sign != ' ' && row.sign == ' ');
        let text = rows.iter().filter(|row| of_kind(row)).map(|row| row.text.as_str()).collect::<Vec<_>>().join("\n");
        let clean = safe(&text);
        if clean == text {
            continue;
        }
        let mut lines = clean.split('\n');
        for row in rows.iter_mut().filter(|row| of_kind(row)) {
            row.text = lines.next()?.to_string();
        }
        if lines.next().is_some() {
            return None;
        }
    }
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_change_is_known_before_it_is_made_and_holds_no_secret() {
        let folder = std::env::temp_dir().join(format!("eva-shown-change-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "one\nkey = SECRET\nthree\n").unwrap();
        let hide = |text: &str| text.replace("SECRET", "[hidden]").replace("begin\nend", "[hidden]");
        let edit = json!({"path": "a.txt", "old_text": "three", "new_text": "four"});
        let change = ShownChange::before("edit_file", &edit, &folder, hide).unwrap();
        let shown: Vec<String> = change.rows.iter().map(|row| format!("{}{} {}", row.sign, row.line, row.text)).collect();
        assert_eq!((change.file.as_str(), shown), ("a.txt", vec![" 2 key = [hidden]".to_string(), "-3 three".into(), "+3 four".into()]));
        // A secret over two lines leaves fewer lines, so there are no rows to show.
        let write = json!({"path": "b.txt", "content": "begin\nend\n"});
        assert_eq!(ShownChange::before("write_file", &write, &folder, hide), None);
        assert_eq!(ShownChange::before("run_command", &json!({"command": "ls"}), &folder, hide), None);
        let mut hidden = ShownChange { file: "a\n.txt".into(), rows: vec![KeptRow { text: "x\u{202e}\x1b]SECRET".into(), ..change.rows[0].clone() }] }.scrubbed(hide).unwrap();
        hidden.write_out();
        assert_eq!((hidden.file.as_str(), hidden.rows[0].text.as_str()), ("a\\x0a.txt", "x<U+202E>\\x1b][hidden]"));
        // How lines end cannot be seen in the rows.
        let ends = json!({"path": "a.txt", "content": "one\r\nkey = SECRET\r\nfour\r\n"});
        assert_eq!(ShownChange::before("write_file", &ends, &folder, hide), None);
        assert_eq!(std::fs::read_to_string(folder.join("a.txt")).unwrap().lines().count(), 3, "nothing was written");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
