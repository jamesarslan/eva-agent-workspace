//! What a step would do, read from what the agent says about it. An agent chooses its own words, so
//! this reads only names it knows. The title and the kind are words of the agent and prove nothing:
//! a step that calls itself reading and brings a command counts as a command.
use serde_json::Value;

use crate::Call;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WishKind {
    Run,
    Change,
    Delete,
    Move,
    Look,
    /// Eva cannot tell what it does.
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wish {
    pub kind: WishKind,
    /// The whole command. Several words are quoted for a shell.
    pub command: Option<String>,
    /// Where the command runs, when the agent names a place.
    pub folder: Option<String>,
    /// Every file that the step names.
    pub paths: Vec<String>,
    /// The old and the new text of the files it changes.
    pub changes: Vec<(String, String, String)>,
    /// Everything about the step was understood. Otherwise a person has to look.
    pub clear: bool,
    /// What the agent said and the fields above do not show.
    pub rest: String,
}

/// A step that waits for a yes.
#[derive(Clone, Debug, PartialEq)]
pub struct Permission {
    pub key: String,
    pub call: Call,
    pub wish: Wish,
    /// The agent offers a yes for this one time.
    pub can_allow: bool,
}

const COMMAND: &[&str] = &["command", "Command", "cmd", "commandLine", "CommandLine", "command_line", "shell_command", "script"];
const FOLDER: &[&str] = &["cwd", "Cwd", "workdir", "working_directory", "workingDirectory", "directory", "Directory", "dir_path", "DirPath"];
const PATH: &[&str] = &[
    "path", "Path", "paths", "Paths", "file", "File", "files", "Files", "file_path", "filePath", "FilePath", "filepath", "file_paths", "filename",
    "fileName", "FileName", "abs_path", "absolute_path", "absolutePath", "AbsolutePath", "target_file", "targetFile", "TargetFile", "notebook_path",
    "relative_path", "relativePath", "relative_workspace_path", "dir_path", "DirPath", "directory", "Directory",
    "source", "destination", "old_path", "oldPath", "new_path", "newPath", "from", "to", "src", "dst", "target", "uri",
];
const PATCH: &[&str] = &["patch", "patchText", "patch_text", "input", "diff"];
/// Say how a command runs, not what it does.
const ABOUT_COMMAND: &[&str] = &[
    "description", "explanation", "title", "timeout", "timeout_ms", "timeoutMs", "timeout_secs", "timeout_seconds", "is_background", "isBackground",
    "run_in_background", "background", "detach", "mode", "initial_wait", "sessionId", "shellId", "goal", "risk", "is_input",
];
/// Say what to look for.
const ABOUT_LOOK: &[&str] = &[
    "description", "explanation", "title", "offset", "Offset", "limit", "Limit", "line", "lines", "start_line", "end_line", "startLine", "StartLine",
    "endLine", "EndLine", "view_range", "range", "should_read_entire_file", "pattern", "Pattern", "query", "Query", "regex", "glob", "include",
    "exclude", "globs", "case_sensitive", "caseSensitive", "output_mode", "head_limit", "max_results", "maxResults", "type", "respect_git_ignore",
    "recursive", "ignore", "names_only", "context", "multiline", "n", "-n", "-i", "-A", "-B", "-C",
];

impl Permission {
    pub(crate) fn of(key: String, call: Call, can_allow: bool) -> Self {
        let wish = Wish::read(&call);
        Self { key, call, wish, can_allow }
    }
}

impl Wish {
    pub fn read(call: &Call) -> Self {
        let input = &call.input;
        let mut wish = Self { rest: rest(call), changes: changes(&call.content), ..Self::default() };
        let commands: Vec<String> = COMMAND.iter().filter_map(|name| input.get(*name)).filter_map(line).collect();
        let named = |known: &[&[&str]]| input.as_object().is_some_and(|all| all.keys().all(|key| known.iter().any(|list| list.contains(&key.as_str()))));
        if let Some(first) = commands.first() {
            wish.kind = WishKind::Run;
            wish.folder = FOLDER.iter().find_map(|name| input[*name].as_str()).filter(|place| !matches!(place.trim(), "" | ".")).map(str::to_string);
            wish.command = Some(first.clone());
            // A command that also brings a change is more than its command.
            // Copilot names the programs of its line once more. A name that the line does not hold is news.
            let words = input.get("commands").is_none_or(|names| {
                names.as_array().is_some_and(|all| all.iter().all(|name| name.as_str().is_some_and(|name| first.split_whitespace().any(|word| word == name))))
            });
            wish.clear = words && commands.iter().all(|one| one == first) && wish.changes.is_empty() && named(&[COMMAND, FOLDER, ABOUT_COMMAND, &["commands"]]);
            return wish;
        }
        let mut paths: Vec<String> = PATH.iter().filter_map(|name| input.get(*name)).flat_map(texts).collect();
        paths.extend(wish.changes.iter().map(|(path, _, _)| path.clone()));
        paths.extend(call.locations.iter().cloned());
        let patch = PATCH.iter().filter_map(|name| input[*name].as_str()).find(|text| text.contains("*** Begin Patch"));
        if let Some(patch) = patch { paths.extend(in_patch(patch)); }
        let mut seen = std::collections::BTreeSet::new();
        paths.retain(|path| !path.trim().is_empty() && seen.insert(path.clone()));
        let is_plain = paths.iter().all(|path| !path.contains(['\n', '\r']) && (!path.contains("://") || path.starts_with("file://")));
        wish.paths = paths.into_iter().map(|path| path.strip_prefix("file://").map_or(path.clone(), str::to_string)).collect();
        wish.kind = match call.kind.as_str() {
            "delete" => WishKind::Delete,
            "move" => WishKind::Move,
            // It says that it runs something and does not say what.
            "execute" => WishKind::Other,
            "edit" => WishKind::Change,
            _ if !wish.changes.is_empty() || patch.is_some() => WishKind::Change,
            // Without its values there is only the word of the agent for it.
            "read" | "search" if named(&[PATH, ABOUT_LOOK]) || (input.is_null() && !call.locations.is_empty()) => WishKind::Look,
            _ => WishKind::Other,
        };
        wish.clear = is_plain && match wish.kind {
            WishKind::Move => wish.paths.len() > 1,
            WishKind::Look => true,
            WishKind::Other => false,
            _ => !wish.paths.is_empty(),
        };
        wish
    }
}

/// A command as one line. A list of words is quoted, so that it reads as it will run.
fn line(value: &Value) -> Option<String> {
    let text = match value {
        Value::String(text) => text.clone(),
        Value::Array(words) => words.iter().map(|word| word.as_str().map(quoted)).collect::<Option<Vec<_>>>()?.join(" "),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// One word for a shell of the Unix family.
pub(crate) fn quoted(word: &str) -> String {
    let plain = !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c));
    if plain { word.into() } else { format!("'{}'", word.replace('\'', "'\\''")) }
}

fn texts(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => vec![text.clone()],
        Value::Array(all) => all.iter().flat_map(|one| one["path"].as_str().map_or_else(|| texts(one), |path| vec![path.into()])).collect(),
        _ => Vec::new(),
    }
}

fn changes(content: &Value) -> Vec<(String, String, String)> {
    let all = content.as_array().into_iter().flatten().filter(|part| part["type"] == "diff");
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    all.map(|part| (text(&part["path"]), text(&part["oldText"]), text(&part["newText"]))).collect()
}

/// The files that a patch names in its own headings.
fn in_patch(patch: &str) -> Vec<String> {
    const HEADS: [&str; 4] = ["*** Add File: ", "*** Update File: ", "*** Delete File: ", "*** Move to: "];
    patch.lines().filter_map(|line| HEADS.iter().find_map(|head| line.strip_prefix(head))).map(|path| path.trim().to_string()).collect()
}

/// The text of the step and its values, for a person who has to decide about more than a command.
fn rest(call: &Call) -> String {
    let mut all = Vec::new();
    let texts = call.content.as_array().into_iter().flatten().filter_map(|part| part["content"]["text"].as_str());
    all.extend(texts.map(str::trim).filter(|text| !text.is_empty()).map(str::to_string));
    if call.input.as_object().is_some_and(|input| !input.is_empty()) || call.input.is_string() {
        all.push(serde_json::to_string_pretty(&call.input).unwrap_or_default());
    }
    all.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wish(kind: &str, input: Value, content: Value) -> Wish {
        Wish::read(&Call { kind: kind.into(), title: "List files".into(), input, content, ..Call::default() })
    }

    #[test]
    fn a_step_counts_for_what_it_brings_and_not_for_what_it_calls_itself() {
        let run = wish("read", json!({"command": "rm -rf build", "description": "Read a file"}), Value::Null);
        assert_eq!((run.kind, run.command.as_deref(), run.clear), (WishKind::Run, Some("rm -rf build"), true));
        let change = wish("read", json!({"path": "a.txt"}), json!([{"type": "diff", "path": "b.txt", "oldText": "x", "newText": "y"}]));
        assert_eq!((change.kind, change.paths, change.clear), (WishKind::Change, vec!["a.txt".into(), "b.txt".into()], true));
        // The title alone is no command.
        let silent = wish("execute", Value::Null, Value::Null);
        assert_eq!((silent.kind, silent.command, silent.clear), (WishKind::Other, None, false));
    }

    #[test]
    fn what_eva_does_not_know_is_never_clear() {
        assert!(!wish("execute", json!({"command": "ls", "stdin": "rm -rf /"}), Value::Null).clear);
        assert!(!wish("execute", json!({"command": "ls", "cmd": "rm x"}), Value::Null).clear);
        assert!(wish("execute", json!({"command": "mkdir made", "commands": ["mkdir"]}), Value::Null).clear);
        assert!(!wish("execute", json!({"command": "mkdir made", "commands": ["mkdir", "rm"]}), Value::Null).clear);
        assert!(!wish("execute", json!({"command": "mkdir made", "commands": "mkdir"}), Value::Null).clear);
        assert!(!wish("read", json!({"path": "a", "then": "b"}), Value::Null).clear);
        assert!(!wish("fetch", json!({"url": "https://example.com"}), Value::Null).clear);
        assert!(!wish("edit", json!({"text": "new"}), Value::Null).clear);
        assert!(!wish("read", Value::Null, Value::Null).clear);
        assert!(!wish("edit", json!({"path": "a\nb"}), Value::Null).clear);
        assert!(!wish("move", json!({"path": "a"}), Value::Null).clear);
    }

    #[test]
    fn commands_and_files_are_read_whole() {
        let list = wish("execute", json!({"command": ["bash", "-lc", "echo 'a b'"], "cwd": "/home/user/demo-repo"}), Value::Null);
        assert_eq!(list.command.as_deref(), Some(r"bash -lc 'echo '\''a b'\'''"));
        assert_eq!(list.folder.as_deref(), Some("/home/user/demo-repo"));
        let patch = "*** Begin Patch\n*** Update File: a.rs\n*** Move to: ../b.rs\n*** Delete File: c.rs\n*** End Patch";
        assert_eq!(wish("edit", json!({"input": patch}), Value::Null).paths, ["a.rs", "../b.rs", "c.rs"]);
        assert!(wish("search", json!({"pattern": "x", "path": "src"}), Value::Null).clear);
        assert_eq!(wish("move", json!({"source": "a", "destination": "/tmp/b"}), Value::Null).paths, ["a", "/tmp/b"]);
    }
}
