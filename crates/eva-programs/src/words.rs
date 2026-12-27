//! Plain-English step summaries and approval titles in Eva's own words, with paths shortened
//! inside the current project folder.

use std::path::Path;

use eva_acp::{Call, Wish, WishKind};
use serde_json::Value;

use crate::process::{name_of, one_line};

/// Shorten `raw` to a path inside `folder` when it lives there, stripping any `file://` prefix
/// and handling macOS `/private/...` symlink aliases.
pub fn relative_path(raw: &str, folder: &Path) -> String {
    let clean = raw.trim().strip_prefix("file://").unwrap_or(raw.trim());
    if clean.is_empty() {
        return String::new();
    }
    let path = Path::new(clean);
    if let Ok(rel) = path.strip_prefix(folder) {
        let s = rel.to_string_lossy();
        return if s.is_empty() { ".".into() } else { s.into_owned() };
    }
    if let Ok(canon_folder) = folder.canonicalize() {
        if let Ok(rel) = path.strip_prefix(&canon_folder) {
            let s = rel.to_string_lossy();
            return if s.is_empty() { ".".into() } else { s.into_owned() };
        }
        if let Ok(canon_path) = path.canonicalize() {
            if let Ok(rel) = canon_path.strip_prefix(&canon_folder) {
                let s = rel.to_string_lossy();
                return if s.is_empty() { ".".into() } else { s.into_owned() };
            }
        } else if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name()) {
            if let Ok(canon_parent) = parent.canonicalize() {
                if let Ok(rel_parent) = canon_parent.strip_prefix(&canon_folder) {
                    let rel = rel_parent.join(file_name);
                    return rel.to_string_lossy().into_owned();
                }
            }
        }
    }
    clean.to_string()
}

/// Whether `raw` points to a file that does not exist yet (resolved against `folder`).
pub fn is_new_file(raw: &str, folder: &Path) -> bool {
    let clean = raw.trim().strip_prefix("file://").unwrap_or(raw.trim());
    if clean.is_empty() {
        return false;
    }
    let path = Path::new(clean);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        folder.join(path)
    };
    !resolved.exists()
}

/// Approval title summary (lowercase leading verb, e.g. `"change calc.py"`, `"write new.py"`,
/// `"run cargo test"`) so `"Claude Code: change calc.py"` reads naturally.
pub fn approval_file_summary(paths: &[String], folder: &Path, verb: &str) -> String {
    let mut rels: Vec<String> = paths
        .iter()
        .map(|p| relative_path(p, folder))
        .filter(|p| !p.is_empty())
        .collect();
    rels.dedup();
    match rels.len() {
        0 => format!("{verb} a file"),
        1 => format!("{verb} {}", rels[0]),
        n => format!("{verb} {} and {} more file{}", rels[0], n - 1, if n - 1 == 1 { "" } else { "s" }),
    }
}

/// Approval title summary for a shell command (e.g. `"run cargo test"`).
pub fn approval_command_summary(command: &str) -> String {
    let cmd = one_line(command, 100);
    if cmd.is_empty() {
        "run a command".into()
    } else {
        format!("run {cmd}")
    }
}

/// Extract the primary file path from a Claude Code tool input, if any.
pub fn claude_file_path<'a>(input: Option<&'a Value>) -> Option<&'a str> {
    let v = input?;
    for key in ["file_path", "notebook_path", "path"] {
        if let Some(s) = v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s);
        }
    }
    None
}

/// Format a Claude Code tool step in Eva's own words (`"Read calc.py"`, `"Change calc.py"`,
/// `"Write new.py"`, `"Run cargo test"`).
pub fn claude_step_summary(
    raw_name: &str,
    input: Option<&Value>,
    folder: &Path,
    new_file: bool,
) -> String {
    let lower = raw_name.trim().to_ascii_lowercase();
    let field = |keys: &[&str]| -> Option<String> {
        let v = input?;
        keys.iter()
            .find_map(|k| v.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    match lower.as_str() {
        "read" => match field(&["file_path", "path"]) {
            Some(p) => format!("Read {}", relative_path(&p, folder)),
            None => "Read a file".into(),
        },
        "edit" | "multiedit" | "notebookedit" => match field(&["file_path", "notebook_path", "path"]) {
            Some(p) => format!("Change {}", relative_path(&p, folder)),
            None => "Change a file".into(),
        },
        "write" => {
            let verb = if new_file { "Write" } else { "Change" };
            match field(&["file_path", "path"]) {
                Some(p) => format!("{verb} {}", relative_path(&p, folder)),
                None => format!("{verb} a file"),
            }
        }
        "bash" | "shell" | "powershell" => match field(&["command", "cmd", "script"]) {
            Some(c) => format!("Run {}", one_line(&c, 120)),
            None => "Run a command".into(),
        },
        "grep" => match (field(&["pattern", "query"]), field(&["path"])) {
            (Some(pat), Some(p)) => format!("Search {} in {}", one_line(&pat, 60), relative_path(&p, folder)),
            (Some(pat), None) => format!("Search {}", one_line(&pat, 80)),
            (None, Some(p)) => format!("Search {}", relative_path(&p, folder)),
            (None, None) => "Search files".into(),
        },
        "glob" => match (field(&["pattern"]), field(&["path"])) {
            (Some(pat), Some(p)) => format!("Find {} in {}", one_line(&pat, 60), relative_path(&p, folder)),
            (Some(pat), None) => format!("Find {}", one_line(&pat, 80)),
            (None, Some(p)) => format!("List {}", relative_path(&p, folder)),
            (None, None) => "Find files".into(),
        },
        "webfetch" => match field(&["url"]) {
            Some(u) => format!("Read {}", host_of(&u)),
            None => "Read a page".into(),
        },
        "websearch" => match field(&["query"]) {
            Some(q) => format!("Search web for {}", one_line(&q, 80)),
            None => "Search the web".into(),
        },
        _ => match field(&["command", "cmd", "file_path", "notebook_path", "path", "pattern", "query", "url"]) {
            Some(s) => format!("{raw_name} {}", one_line(&relative_path(&s, folder), 100)),
            None => raw_name.to_string(),
        },
    }
}

/// Extract the primary file path from an ACP [`Call`], if any.
pub fn acp_file_path(call: &Call) -> Option<String> {
    let wish = Wish::read(call);
    wish.paths.into_iter().next()
}

/// Format an ACP tool step in Eva's own words using `kind`, `name`, `args`/`rawInput`, and
/// `locations` (so Antigravity's `"File calc.py"` with `name: "read_file"` becomes `"Read calc.py"`).
pub fn acp_step_summary(call: &Call, folder: &Path, new_file: bool) -> String {
    let wish = Wish::read(call);
    let lower_name = call.name.trim().to_ascii_lowercase();
    let lower_kind = call.kind.trim().to_ascii_lowercase();
    let first_path = wish.paths.first().map(|p| relative_path(p, folder));
    let arg_str = |keys: &[&str]| -> Option<String> {
        keys.iter()
            .find_map(|k| call.input.get(*k).and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };

    if wish.kind == WishKind::Run
        || lower_kind == "execute"
        || matches!(lower_name.as_str(), "bash" | "shell" | "run_command" | "run_shell" | "execute")
    {
        if let Some(cmd) = wish.command.or_else(|| arg_str(&["command", "Command", "cmd", "commandLine", "CommandLine"])) {
            return format!("Run {}", one_line(&cmd, 120));
        }
        let title = strip_folder_from_text(&call.title, folder);
        return if title.is_empty() { "Run a command".into() } else { format!("Run {}", one_line(&title, 120)) };
    }

    if wish.kind == WishKind::Delete || lower_kind == "delete" || lower_name.contains("delete") || lower_name.contains("remove_file") {
        return match first_path {
            Some(p) => format!("Delete {p}"),
            None => "Delete a file".into(),
        };
    }

    if wish.kind == WishKind::Move || lower_kind == "move" || lower_name == "move_file" || lower_name == "rename_file" {
        if wish.paths.len() >= 2 {
            return format!(
                "Move {} to {}",
                relative_path(&wish.paths[0], folder),
                relative_path(&wish.paths[1], folder)
            );
        }
        return match first_path {
            Some(p) => format!("Move {p}"),
            None => "Move a file".into(),
        };
    }

    if wish.kind == WishKind::Change
        || lower_kind == "edit"
        || matches!(
            lower_name.as_str(),
            "edit" | "edit_file" | "write" | "write_file" | "write_to_file" | "create_file"
                | "replace_file_content" | "multi_replace_file_content" | "apply_patch"
        )
    {
        let verb = if new_file { "Write" } else { "Change" };
        return match first_path {
            Some(p) => format!("{verb} {p}"),
            None => format!("{verb} a file"),
        };
    }

    if matches!(lower_name.as_str(), "list_dir" | "list_directory" | "ls") {
        return match first_path {
            Some(p) => format!("List {p}"),
            None => "List .".into(),
        };
    }

    if matches!(lower_name.as_str(), "glob" | "find_by_name" | "find_files") {
        return match (arg_str(&["pattern", "Pattern", "glob", "query", "Query"]), first_path) {
            (Some(pat), Some(p)) => format!("Find {} in {p}", one_line(&pat, 60)),
            (Some(pat), None) => format!("Find {}", one_line(&pat, 80)),
            (None, Some(p)) => format!("Find in {p}"),
            (None, None) => "Find files".into(),
        };
    }

    if lower_kind == "search"
        || matches!(lower_name.as_str(), "grep" | "grep_search" | "search_files" | "ripgrep" | "codebase_search")
    {
        return match (arg_str(&["pattern", "Pattern", "query", "Query"]), first_path) {
            (Some(pat), Some(p)) => format!("Search {} in {p}", one_line(&pat, 60)),
            (Some(pat), None) => format!("Search {}", one_line(&pat, 80)),
            (None, Some(p)) => format!("Search {p}"),
            (None, None) => "Search files".into(),
        };
    }

    if lower_kind == "read"
        || wish.kind == WishKind::Look
        || matches!(lower_name.as_str(), "read" | "read_file" | "view_file" | "view_file_outline" | "view_code_item")
    {
        return match first_path {
            Some(p) => format!("Read {p}"),
            None => "Read a file".into(),
        };
    }

    if lower_kind == "fetch" || matches!(lower_name.as_str(), "read_page" | "read_url_content" | "webfetch" | "fetch") {
        return match arg_str(&["url", "Url", "uri"]) {
            Some(u) => format!("Read {}", host_of(&u)),
            None => "Read a page".into(),
        };
    }

    if matches!(lower_name.as_str(), "web_search" | "search_web" | "websearch") {
        return match arg_str(&["query", "Query"]) {
            Some(q) => format!("Search web for {}", one_line(&q, 80)),
            None => "Search the web".into(),
        };
    }

    let title = one_line(&strip_folder_from_text(&call.title, folder), 140);
    if !title.is_empty() {
        return title;
    }
    if let Some(p) = first_path {
        return p;
    }
    if !call.name.trim().is_empty() {
        return call.name.trim().to_string();
    }
    name_of(call).into()
}

/// Convert a finished/imperative step summary (`"Read calc.py"`, `"Change calc.py"`, `"Write new.py"`,
/// `"Run cargo test"`) into its running form (`"Reading calc.py"`, `"Changing calc.py"`, …).
pub fn running_summary(summary: &str) -> String {
    let trimmed = summary.trim();
    for (verb, ing) in [
        ("Read ", "Reading "),
        ("Change ", "Changing "),
        ("Write ", "Writing "),
        ("Run ", "Running "),
        ("Search ", "Searching "),
        ("Find ", "Finding "),
        ("List ", "Listing "),
        ("Delete ", "Deleting "),
        ("Move ", "Moving "),
    ] {
        if let Some(rest) = trimmed.strip_prefix(verb) {
            return format!("{ing}{rest}");
        }
    }
    trimmed.to_string()
}

fn strip_folder_from_text(text: &str, folder: &Path) -> String {
    let folder_s = folder.to_string_lossy();
    let mut out = text.to_string();
    if !folder_s.is_empty() {
        let with_sep = format!("{}/", folder_s.trim_end_matches('/'));
        out = out.replace(&with_sep, "");
    }
    if let Ok(canon) = folder.canonicalize() {
        let canon_s = canon.to_string_lossy();
        let with_sep = format!("{}/", canon_s.trim_end_matches('/'));
        out = out.replace(&with_sep, "");
    }
    out
}

fn host_of(url: &str) -> String {
    let without_scheme = url.trim().split_once("://").map_or(url.trim(), |(_, rest)| rest);
    let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or(without_scheme);
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, after)| after);
    host_port.split(':').next().filter(|h| !h.is_empty()).unwrap_or(url.trim()).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn relative_path_shortens_paths_inside_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("calc.py");
        std::fs::write(&file, "x = 1\n").unwrap();
        assert_eq!(relative_path(&file.to_string_lossy(), tmp.path()), "calc.py");
        assert_eq!(relative_path(&format!("file://{}", file.display()), tmp.path()), "calc.py");
        let fresh = tmp.path().join("new.py");
        assert_eq!(relative_path(&fresh.to_string_lossy(), tmp.path()), "new.py");
        assert!(is_new_file(&fresh.to_string_lossy(), tmp.path()));
        assert!(!is_new_file(&file.to_string_lossy(), tmp.path()));
    }

    #[test]
    fn claude_and_acp_steps_use_evas_plain_words() {
        let tmp = tempfile::tempdir().unwrap();
        let existing = tmp.path().join("calc.py");
        std::fs::write(&existing, "def add(a, b): return a + b\n").unwrap();
        let created = tmp.path().join("fresh.py");

        assert_eq!(
            claude_step_summary("Read", Some(&json!({"file_path": existing})), tmp.path(), false),
            "Read calc.py"
        );
        assert_eq!(
            claude_step_summary("Write", Some(&json!({"file_path": existing})), tmp.path(), false),
            "Change calc.py"
        );
        assert_eq!(
            claude_step_summary("Write", Some(&json!({"file_path": created})), tmp.path(), true),
            "Write fresh.py"
        );
        assert_eq!(
            claude_step_summary("Bash", Some(&json!({"command": "cargo test"})), tmp.path(), false),
            "Run cargo test"
        );

        let agy_read = Call {
            id: "c1".into(),
            name: "read_file".into(),
            title: "File calc.py".into(),
            kind: "read".into(),
            input: json!({"Path": existing}),
            locations: vec![existing.to_string_lossy().into_owned()],
            ..Call::default()
        };
        assert_eq!(acp_step_summary(&agy_read, tmp.path(), false), "Read calc.py");
        assert_eq!(running_summary("Read calc.py"), "Reading calc.py");
        assert_eq!(running_summary("Change calc.py"), "Changing calc.py");
        assert_eq!(running_summary("Write fresh.py"), "Writing fresh.py");
        assert_eq!(running_summary("Run cargo test"), "Running cargo test");
    }
}
