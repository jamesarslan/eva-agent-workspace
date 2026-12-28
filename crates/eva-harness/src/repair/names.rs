//! Argument names of other agent programs, taken for Eva's own.
//!
//! A model that learned another program sends `file_path` where Eva's tools want `path`. The
//! meaning is the same, so the call is checked, approved and run under Eva's name. A name that
//! means something else is not listed: `offset` can count from zero, a `limit` of lines is not
//! an `end_line`, and `timeout_ms` has another unit.

use serde_json::{Map, Value};

/// A name of Eva and those that mean the same. The others are written without case and signs, so
/// that `filePath` and `file_path` are one entry. Eva's own name in another spelling is known too.
type SameName = (&'static str, &'static [&'static str]);

const FILE: SameName = ("path", &["filepath", "file", "filename", "absolutepath", "targetfile"]);

const FOLDER: &[&str] =
    &["dirpath", "directorypath", "folderpath", "directory", "dir", "folder", "absolutepath", "targetdirectory"];

const OLD: SameName = ("old_text", &["oldstring", "oldstr", "old", "search", "find"]);
const NEW: SameName = ("new_text", &["newstring", "newstr", "new", "replace", "replacement"]);
const ALL: SameName = ("replace_all", &["allowmultiple"]);

/// `command` is the argument of `run_shell`, which has no program and no list. Its calls go by the
/// name of `run_command`, and the schema says which of the two it is.
const COMMAND: &[SameName] = &[
    ("command", &["cmd", "commandline", "shellcommand"]),
    ("program", &["command", "cmd", "executable"]),
    ("args", &["arguments"]),
    ("cwd", &["workdir", "workingdir", "workingdirectory", "directory", "dir", "dirpath"]),
    ("timeout_secs", &["timeout", "timeoutseconds", "timeoutsec", "timeouts"]),
];

fn names_of(tool: &str) -> &'static [SameName] {
    match tool {
        "read_file" => &[FILE, ("start_line", &["linestart", "fromline"]), ("end_line", &["lineend", "toline"])],
        "write_file" => &[FILE, ("content", &["contents", "filecontent", "filetext", "text", "data"])],
        "edit_file" => &[FILE, OLD, NEW, ALL],
        "list_dir" => &[("path", FOLDER)],
        "search_files" => &[
            ("query", &["pattern", "search", "searchstring", "searchterm", "text"]),
            ("path", &["dirpath", "directory", "dir", "folder", "filepath", "file"]),
            ("max_matches", &["maxresults", "limit", "headlimit"]),
        ],
        "run_command" => COMMAND,
        "call_plugin" | "use_plugin_tool" => &[("arguments", &["args", "parameters"]), ("tool", &["toolname"])],
        "load_tools" => &[("names", &["plugins", "toolnames"])],
        "read_skill" => &[("name", &["skill", "skillname"])],
        _ => &[],
    }
}

/// Put the arguments of a call to `tool` under the names its schema has, and say whether that
/// changed anything.
pub(super) fn understand(tool: &str, schema: &Value, arguments: &mut Value) -> bool {
    let Some(fields) = arguments.as_object_mut() else { return false };
    rename(names_of(tool), schema, fields)
}

/// Only where the right name is missing and exactly one of the others was sent. A name the
/// schema has itself is never taken for another one.
fn rename(names: &[SameName], schema: &Value, fields: &mut Map<String, Value>) -> bool {
    let Some(known) = schema["properties"].as_object() else { return false };
    let mut changed = false;
    for (right, others) in names {
        if !known.contains_key(*right) || fields.contains_key(*right) {
            continue;
        }
        let same = |sent: &&String| {
            let sent_plain = plain(sent);
            !known.contains_key(*sent) && (sent_plain == plain(right) || others.contains(&sent_plain.as_str()))
        };
        let mut found = fields.keys().filter(same);
        let (Some(name), None) = (found.next().cloned(), found.next()) else { continue };
        if !means_the_same(right, &name, &fields[&name]) {
            continue;
        }
        if let Some(value) = fields.remove(&name) {
            fields.insert(right.to_string(), value);
            changed = true;
        }
    }
    changed
}

/// A whole command line is no program: a person would be asked about a call that cannot start.
/// What only a pattern can find is no plain text: the search would find nothing and not say why.
fn means_the_same(right: &str, sent: &str, value: &Value) -> bool {
    let is_without = |signs: fn(char) -> bool| value.as_str().is_some_and(|text| !text.contains(signs));
    match (right, plain(sent).as_str()) {
        ("program", _) => is_without(char::is_whitespace),
        ("query", "pattern") => is_without(|c| "*+?|\\^$()[]{}".contains(c)),
        _ => true,
    }
}

fn plain(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_lowercase()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::default_tools;
    use serde_json::json;

    fn understood(tool: &str, schema: &Value, sent: Value) -> Value {
        let mut arguments = sent.clone();
        let changed = understand(tool, schema, &mut arguments);
        assert_eq!(changed, arguments != sent, "{sent}");
        arguments
    }

    fn schema_of(tool: &str) -> Value {
        default_tools().iter().find(|known| known.name() == tool).unwrap().parameters_schema()
    }

    #[test]
    fn every_listed_name_leads_to_a_name_of_its_tool_and_to_one_only() {
        for tool in default_tools() {
            let schema = tool.parameters_schema();
            let known = schema["properties"].as_object().unwrap();
            for (right, others) in names_of(tool.name()) {
                for other in others.iter().filter(|_| known.contains_key(*right)) {
                    assert_eq!(plain(other), **other, "{other} is not written plainly");
                    assert_eq!(
                        understood(tool.name(), &schema, json!({*other: "x"})),
                        json!({*right: "x"}),
                        "{} {other}",
                        tool.name()
                    );
                }
            }
        }
    }

    #[test]
    fn a_name_the_schema_has_itself_keeps_its_meaning() {
        let schema = json!({"properties": {"path": {}, "file": {}, "command": {}, "program": {}}});
        assert_eq!(understood("read_file", &schema, json!({"file": "a"})), json!({"file": "a"}));
        assert_eq!(understood("run_command", &schema, json!({"command": "ls"})), json!({"command": "ls"}));
        assert_eq!(understood("another_tool", &schema, json!({"file_path": "a"})), json!({"file_path": "a"}));
    }

    #[test]
    fn names_and_values_with_another_meaning_stay() {
        for (tool, sent) in [
            ("read_file", json!({"path": "a", "offset": 5, "limit": 10})),
            ("run_command", json!({"program": "ls", "timeout_ms": 5000})),
            ("run_command", json!({"command": "ls -l"})),
            ("run_command", json!({"command": ["ls", "-l"]})),
            ("search_files", json!({"pattern": "colou?r"})),
            ("search_files", json!({"pattern": "one|two"})),
            ("edit_file", json!({"path": "a", "old": "x", "old_string": "y"})),
            ("read_file", json!("a.txt")),
        ] {
            assert_eq!(understood(tool, &schema_of(tool), sent.clone()), sent);
        }
    }

}
