//! Short texts for the tools that [`HarnessTuning::core`](crate::tuning::HarnessTuning::core)
//! shows from the start. They are the same for every context window.

use serde_json::Value;

use crate::tool::{Tool, ToolSpec};

struct CoreText {
    tool: &'static str,
    description: &'static str,
    /// The arguments with their words, or none where the name says enough. An argument that is
    /// not listed keeps its own words, so that a new one is never left without.
    arguments: &'static [(&'static str, &'static str)],
}

const CORE_TEXTS: &[CoreText] = &[
    CoreText {
        tool: "read_file",
        description: "Read a text, picture, PDF, Office file or video, whole or in part.",
        arguments: &[
            ("path", "Relative to the folder you work in."),
            ("start_line", ""),
            ("end_line", ""),
            ("numbered", "Only to tell a person a line number."),
        ],
    },
    CoreText {
        tool: "write_file",
        description: "Create a file, or replace all of its text. Missing folders are created.",
        arguments: &[("path", ""), ("content", "")],
    },
    CoreText {
        tool: "edit_file",
        description: "Replace old_text, copied exactly from the file, with new_text. It must occur once, unless replace_all is true.",
        arguments: &[("path", ""), ("old_text", ""), ("new_text", ""), ("replace_all", "")],
    },
    CoreText {
        tool: "list_dir",
        description: "List what is in a folder.",
        arguments: &[("path", "")],
    },
    CoreText {
        tool: "search_files",
        description: "Find a piece of text, not a pattern, in the files below a folder. Shows path, line number and line.",
        arguments: &[("query", ""), ("path", "A folder or a file. Everything if left out."), ("max_matches", "")],
    },
    CoreText {
        tool: "run_command",
        description: if cfg!(windows) {
            "Run a program such as git without a shell. For dir, pipes, && and >, run cmd with args [\"/C\", \"the whole line\"]."
        } else {
            "Run a program such as ls, find or git without a shell. For pipes, && and >, run sh with args [\"-c\", \"the whole line\"]."
        },
        arguments: &[("program", ""), ("args", ""), ("cwd", "Folder for this call only."), ("timeout_secs", "")],
    },
];

/// What the model reads about `tool`, or `None` for a tool without a short text.
pub(crate) fn core_spec(tool: &dyn Tool) -> Option<ToolSpec> {
    let text = CORE_TEXTS.iter().find(|text| text.tool == tool.name())?;
    let mut spec = tool.spec();
    spec.description = text.description.to_string();
    let fields = spec.parameters_schema.get_mut("properties").and_then(Value::as_object_mut);
    for (name, field) in fields.into_iter().flatten() {
        let words = text.arguments.iter().find(|(argument, _)| argument == name);
        let (Some((_, words)), Some(field)) = (words, field.as_object_mut()) else { continue };
        field.remove("description");
        if !words.is_empty() {
            field.insert("description".into(), Value::from(*words));
        }
    }
    Some(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::default_tools;

    #[test]
    fn a_short_text_changes_words_and_nothing_else() {
        let mut texts = CORE_TEXTS.iter().map(|text| text.tool).collect::<Vec<_>>();
        for tool in default_tools() {
            let short = core_spec(tool.as_ref()).unwrap_or_else(|| panic!("no short text for {}", tool.name()));
            texts.retain(|name| *name != tool.name());
            assert_eq!(short.name, tool.name());
            let plain = |schema: &Value| crate::tool::compact_schema(schema);
            assert_eq!(plain(&short.parameters_schema), tool.compact_parameters_schema(), "{}", tool.name());
            assert!(short.description.matches(". ").count() <= 1, "two sentences at most: {}", short.description);
        }
        assert!(texts.is_empty(), "no tool for {texts:?}");
    }

    #[test]
    fn every_argument_a_short_text_names_exists() {
        for tool in default_tools() {
            let Some(text) = CORE_TEXTS.iter().find(|text| text.tool == tool.name()) else { continue };
            let schema = tool.parameters_schema();
            for (argument, _) in text.arguments {
                assert!(schema["properties"].get(argument).is_some(), "{} has no {argument}", text.tool);
            }
        }
    }
}
