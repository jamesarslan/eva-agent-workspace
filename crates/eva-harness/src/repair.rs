//! A call as it was meant, before anybody checks or approves it: names that other programs use
//! for the same argument, and harmless mistakes in the shape of a call.
//!
//! Both lists are closed. The names are in [`names`]. The mistakes are arguments sent as text or
//! inside a code fence, a number, a yes or no, a list or an object sent as text, one text where a
//! list of texts belongs, null for a field that may be left out, and a file whose text a server took
//! for JSON. Such a correction only counts when the whole call fits its schema afterwards.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Deref;

use serde_json::value::RawValue;
use serde_json::{Map, Value};

use crate::message::ToolCall;
use crate::schema;
use crate::tool::default_tools;

mod names;

/// What is written to a file or run as a command stays exactly as it arrived. The one exception is
/// [`content_as_text`].
const NEVER_TOUCHED: &[&str] = &["content", "old_text", "new_text", "program", "args", "command"];

/// How the note under the result of a corrected call begins. Lines like it are left out when a
/// model copies them into a file.
pub(crate) const NOTE_START: &str = "[eva: corrected the arguments of this call:";

/// More corrections than this are counted instead of named.
const MOST_NAMED: usize = 4;

/// A call as it is checked, approved and run.
pub(crate) struct ReadyCall<'a> {
    call: Cow<'a, ToolCall>,
    note: Option<String>,
}

impl<'a> ReadyCall<'a> {
    /// The call as the model sent it.
    pub(crate) fn unchanged(call: &'a ToolCall) -> Self {
        Self { call: Cow::Borrowed(call), note: None }
    }

    /// The call with its arguments under the names the schema has. The model is not told: what
    /// it sent was understood, and will be the next time.
    pub(crate) fn renamed(call: &'a ToolCall, schema: &Value) -> Self {
        let Ok(mut arguments) = serde_json::from_str(&call.arguments) else { return Self::unchanged(call) };
        if names::understand(&call.name, schema, &mut arguments) {
            Self::with_arguments(call, &arguments, None)
        } else {
            Self::unchanged(call)
        }
    }

    /// The renamed call with harmless mistakes corrected as well, if that makes it fit.
    pub(crate) fn corrected(call: &'a ToolCall, schema: &Value) -> Self {
        match correct(call, schema) {
            Some((arguments, changes)) => Self::with_arguments(call, &arguments, Some(note(&changes))),
            None => Self::renamed(call, schema),
        }
    }

    fn with_arguments(call: &ToolCall, arguments: &Value, note: Option<String>) -> Self {
        Self { call: Cow::Owned(ToolCall { arguments: arguments.to_string(), ..call.clone() }), note }
    }

    /// This call in another form, with the same note.
    pub(crate) fn map(self, change: impl FnOnce(ToolCall) -> ToolCall) -> Self {
        Self { call: Cow::Owned(change(self.call.into_owned())), ..self }
    }

    /// The result of this call, saying what was corrected.
    pub(crate) fn with_note(&self, mut result: String) -> String {
        if let Some(note) = &self.note {
            if !result.is_empty() && !result.ends_with('\n') {
                result.push('\n');
            }
            result.push_str(note);
            result.push('\n');
        }
        result
    }
}

/// The arguments a finished call ran with. The conversation keeps them as the model sent them.
pub(crate) fn arguments_that_ran(call: &ToolCall) -> Option<Value> {
    let tool = default_tools().into_iter().find(|tool| tool.name() == call.name);
    let ready = tool.map_or_else(|| ReadyCall::unchanged(call), |tool| ReadyCall::corrected(call, &tool.parameters_schema()));
    serde_json::from_str(&ready.arguments).ok()
}

/// A result without the note under it, for comparing two of them.
pub(crate) fn without_note(result: &str) -> &str {
    let result = result.trim_end();
    match result.rsplit_once('\n') {
        Some((before, last)) if last.starts_with(NOTE_START) => before.trim_end(),
        _ => result,
    }
}

impl Deref for ReadyCall<'_> {
    type Target = ToolCall;

    fn deref(&self) -> &ToolCall {
        &self.call
    }
}

fn note(changes: &[String]) -> String {
    let named = changes[..changes.len().min(MOST_NAMED)].join("; ");
    let more = match changes.len().saturating_sub(MOST_NAMED) {
        0 => String::new(),
        more => format!("; and {more} more like these"),
    };
    format!("{NOTE_START} {named}{more}. Send them like this next time.]")
}

fn correct(call: &ToolCall, schema: &Value) -> Option<(Value, Vec<String>)> {
    let mut changes = Vec::new();
    let mut value = read_object(&call.arguments, &mut changes)?;
    names::understand(&call.name, schema, &mut value);
    if schema::validate(schema, &value).is_err() {
        correct_parts(schema, &mut value, "", &mut changes);
        content_as_text(&call.arguments, schema, &mut value, &mut changes);
        // A list that came as text only now shows the names in it.
        names::understand(&call.name, schema, &mut value);
    }
    let fits = !changes.is_empty() && schema::validate(schema, &value).is_ok();
    fits.then_some((value, changes))
}

fn read_object(arguments: &str, changes: &mut Vec<String>) -> Option<Value> {
    let fenced = inside_fence(arguments);
    if fenced.is_some() {
        changes.push("the arguments are a plain JSON object, without a code fence".to_string());
    }
    match serde_json::from_str(fenced.unwrap_or(arguments)).ok()? {
        Value::String(text) => {
            changes.push("the arguments are a JSON object, not text".to_string());
            serde_json::from_str(&text).ok().filter(Value::is_object)
        }
        value => Some(value).filter(Value::is_object),
    }
}

/// What a code fence around the whole text holds.
pub(crate) fn inside_fence(text: &str) -> Option<&str> {
    let (language, body) = text.trim().strip_prefix("```")?.strip_suffix("```")?.split_once('\n')?;
    (language.trim().chars().all(char::is_alphanumeric) && !body.contains("```")).then_some(body)
}

fn correct_parts(schema: &Value, value: &mut Value, path: &str, changes: &mut Vec<String>) {
    match value {
        Value::Object(fields) => correct_fields(schema, fields, path, changes),
        Value::Array(items) => {
            for (index, item) in items.iter_mut().enumerate() {
                correct_parts(&schema["items"], item, &format!("{path}[{index}]"), changes);
            }
        }
        _ => {}
    }
}

fn correct_fields(schema: &Value, fields: &mut Map<String, Value>, path: &str, changes: &mut Vec<String>) {
    let Some(known) = schema["properties"].as_object() else { return };
    for (name, wanted) in known {
        if NEVER_TOUCHED.contains(&name.as_str()) {
            continue;
        }
        let Some(value) = fields.get_mut(name) else { continue };
        let path = if path.is_empty() { name.clone() } else { format!("{path}.{name}") };
        if value.is_null() {
            if may_be_left_out(schema, name, wanted) {
                fields.remove(name);
                changes.push(format!("{path} is left out, not null"));
            }
            continue;
        }
        if let Some((corrected, shape)) = value.as_str().and_then(|text| read_text(text, wanted)) {
            *value = corrected;
            changes.push(format!("{path} is {shape}, not text"));
        }
        correct_parts(wanted, value, &path, changes);
    }
}

/// Some model servers take the text of a file for JSON when it looks like it, and send a number or
/// an object. It becomes text again with its fields in the order they were sent. How the model had
/// spaced the lines is lost at the server, so an object gets the usual two spaces.
fn content_as_text(sent: &str, schema: &Value, value: &mut Value, changes: &mut Vec<String>) {
    if schema["properties"]["content"]["type"] != "string" {
        return;
    }
    let Some(content) = value.get_mut("content").filter(|content| !content.is_string() && !content.is_null()) else { return };
    let Ok(fields) = serde_json::from_str::<BTreeMap<String, &RawValue>>(sent) else { return };
    let same = |field: &&&RawValue| serde_json::from_str::<Value>(field.get()).is_ok_and(|field| field == *content);
    let Some(field) = fields.values().find(same) else { return };
    let text = over_lines(field.get());
    *content = text.into();
    changes.push("content is text, not JSON".to_string());
}

/// JSON over several lines, every name, number and text exactly as in `json`.
fn over_lines(json: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    let mut in_text = false;
    let mut escaped = false;
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    // An empty list or object stays on its line.
    let mut opened = false;
    for c in json.chars() {
        if in_text {
            out.push(c);
            (in_text, escaped) = (escaped || c != '"', c == '\\' && !escaped);
            continue;
        }
        if c.is_whitespace() {
            continue;
        }
        let closes = matches!(c, '}' | ']');
        if closes {
            depth -= 1;
        }
        if opened != closes {
            line(&mut out, depth);
        }
        opened = matches!(c, '{' | '[');
        in_text = c == '"';
        match c {
            '{' | '[' => {
                out.push(c);
                depth += 1;
            }
            ',' => {
                out.push(c);
                line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c => out.push(c),
        }
    }
    out
}

/// Whether null can only have meant that this field is not given.
fn may_be_left_out(schema: &Value, name: &str, wanted: &Value) -> bool {
    let required = schema["required"].as_array().is_some_and(|names| names.iter().any(|n| n == name));
    let null_means_something = wanted["type"].as_str().is_none_or(|kind| kind == "null") || wanted["nullable"] == true;
    !required && !null_means_something
}

/// The value a text stands for where the schema wants something else, and what to call it.
fn read_text(text: &str, wanted: &Value) -> Option<(Value, String)> {
    let plain = text.trim();
    match wanted["type"].as_str()? {
        "integer" => {
            let number = plain.parse::<i64>().ok().filter(|number| number.to_string() == plain)?;
            Some((number.into(), format!("the number {number}")))
        }
        "number" => {
            let number = serde_json::from_str::<Value>(plain).ok().filter(Value::is_number)?;
            let shape = format!("the number {number}");
            Some((number, shape))
        }
        "boolean" => {
            let yes = match plain {
                "true" | "True" => true,
                "false" | "False" => false,
                _ => return None,
            };
            Some((yes.into(), yes.to_string()))
        }
        "object" => {
            let object = serde_json::from_str(plain).ok().filter(Value::is_object)?;
            Some((object, "an object".to_string()))
        }
        "array" => read_list(text, wanted).map(|list| (list, "a list".to_string())),
        _ => None,
    }
}

/// A list written as text, or one text where a list of texts is wanted. Text that only looks
/// like a list is left alone: as one item it would mean something else.
fn read_list(text: &str, wanted: &Value) -> Option<Value> {
    let plain = text.trim();
    if plain.starts_with(['[', '{']) {
        return serde_json::from_str(plain).ok().filter(Value::is_array);
    }
    (wanted["items"]["type"] == "string" && !plain.is_empty()).then(|| Value::Array(vec![text.into()]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::Tool;
    use crate::tools::{EditFileTool, ReadFileTool, RunCommandTool, WriteFileTool};
    use serde_json::json;

    fn call(arguments: &str) -> ToolCall {
        ToolCall { id: "1".into(), name: "tool".into(), arguments: arguments.into(), provider_data: None }
    }

    /// The arguments after the correction and the note, or `None` when the call was left alone.
    fn corrected(schema: &Value, arguments: &str) -> Option<(Value, String)> {
        let asked = call(arguments);
        let ready = ReadyCall::corrected(&asked, schema);
        match ready.note.clone() {
            Some(note) => Some((serde_json::from_str(&ready.arguments).unwrap(), note)),
            None => {
                assert_eq!(ready.arguments, arguments, "a call that is not corrected stays as it was sent");
                assert_eq!(ready.with_note("result".into()), "result");
                None
            }
        }
    }

    fn list_schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "names": {"type": "array", "items": {"type": "string"}},
                "depth": {"type": "number"},
                "filter": {"type": "object", "properties": {"limit": {"type": "integer"}}},
                "steps": {"type": "array", "items": {"type": "object", "properties": {
                    "title": {"type": "string"}, "done": {"type": "boolean"}
                }, "required": ["title"]}},
                "parent": {"type": ["string", "null"]},
                "owner": {"type": "string", "nullable": true},
            },
            "additionalProperties": false
        })
    }

    #[test]
    fn arguments_sent_as_text_or_in_a_fence_are_read_once() {
        let schema = ReadFileTool.parameters_schema();
        let wanted = json!({"path": "a.txt"});
        for sent in [
            r#""{\"path\": \"a.txt\"}""#,
            "```json\n{\"path\": \"a.txt\"}\n```",
            "\n```\n{\"path\": \"a.txt\"}\n```\n",
        ] {
            assert_eq!(corrected(&schema, sent).unwrap().0, wanted, "{sent}");
        }
        let twice = serde_json::to_string(&serde_json::to_string(r#"{"path": "a.txt"}"#).unwrap()).unwrap();
        for sent in [twice.as_str(), "", "{\"path\": \"a.txt\"", "[\"a.txt\"]", "\"a.txt\"", "```json\n{\"path\": \"a.t"] {
            assert_eq!(corrected(&schema, sent), None, "{sent}");
        }
    }

    #[test]
    fn numbers_and_yes_or_no_sent_as_text_get_the_type_the_schema_wants() {
        let schema = ReadFileTool.parameters_schema();
        let (args, note) =
            corrected(&schema, r#"{"path": "5", "start_line": "5", "end_line": " 12 ", "numbered": "true"}"#).unwrap();
        assert_eq!(args, json!({"path": "5", "start_line": 5, "end_line": 12, "numbered": true}));
        assert_eq!(
            note,
            "[eva: corrected the arguments of this call: end_line is the number 12, not text; numbered is true, not text; start_line is the number 5, not text. Send them like this next time.]"
        );
        for wrong in ["five", "5 lines", "05", "+5", "5.5", "", "1e3", "0"] {
            let sent = json!({"path": "a", "start_line": wrong}).to_string();
            assert_eq!(corrected(&schema, &sent), None, "{sent}");
        }
        assert_eq!(corrected(&schema, r#"{"path": "a", "numbered": "yes"}"#), None);
        assert_eq!(corrected(&list_schema(), r#"{"depth": "2.5"}"#).unwrap().0, json!({"depth": 2.5}));
    }

    #[test]
    fn a_list_sent_as_text_becomes_a_list_but_never_a_guess() {
        let schema = list_schema();
        let list = |sent: &str| corrected(&schema, sent).map(|(args, _)| args);
        assert_eq!(list(r#"{"names": "write_file"}"#), Some(json!({"names": ["write_file"]})));
        assert_eq!(list(r#"{"names": "[\"a\", \"b\"]"}"#), Some(json!({"names": ["a", "b"]})));
        assert_eq!(list(r#"{"filter": "{\"limit\": \"3\"}"}"#), Some(json!({"filter": {"limit": 3}})));
        assert_eq!(
            list(r#"{"steps": "[{\"title\": \"Look\", \"done\": \"false\"}]"}"#),
            Some(json!({"steps": [{"title": "Look", "done": false}]}))
        );
        for sent in [r#"{"names": "['a', 'b']"}"#, r#"{"names": ""}"#, r#"{"names": 5}"#, r#"{"steps": "Look"}"#] {
            assert_eq!(list(sent), None, "{sent}");
        }
    }

    #[test]
    fn null_goes_only_where_it_can_only_mean_not_given() {
        let schema = ReadFileTool.parameters_schema();
        assert_eq!(
            corrected(&schema, r#"{"path": "a", "start_line": null, "end_line": null}"#).unwrap().0,
            json!({"path": "a"})
        );
        assert_eq!(corrected(&schema, r#"{"path": null}"#), None, "a required field stays");
        assert_eq!(corrected(&list_schema(), r#"{"parent": null}"#), None);
        assert_eq!(corrected(&list_schema(), r#"{"owner": null, "names": "a"}"#), None, "null may mean something here");
    }

    #[test]
    fn a_call_that_still_does_not_fit_is_left_exactly_as_it_was() {
        let schema = ReadFileTool.parameters_schema();
        for sent in [r#"{"file": "a", "start_line": "5"}"#, r#"{"start_line": "5"}"#, r#"{"path": "a", "start_line": "0"}"#] {
            assert_eq!(corrected(&schema, sent), None, "{sent}");
        }
        let fine = r#"{ "path" : "a" , "start_line" : 5 }"#;
        assert_eq!(corrected(&schema, fine), None);
    }

    #[test]
    fn text_for_files_and_commands_is_never_touched() {
        let run = RunCommandTool.parameters_schema();
        for sent in [
            r#"{"program": "git", "args": "status"}"#,
            r#"{"program": "git", "args": "[\"status\"]"}"#,
            r#"{"program": "git", "args": null}"#,
            r#"{"program": "git", "args": ["log", 5]}"#,
        ] {
            assert_eq!(corrected(&run, sent), None, "{sent}");
        }
        let args = json!(["-c", "print('5', \"true\", null)\n", " [\"x\"] ", "```\n5\n```"]);
        let sent = json!({"program": " python3 ", "args": args, "timeout_secs": "5"});
        let (fixed, _) = corrected(&run, &sent.to_string()).unwrap();
        assert_eq!(fixed, json!({"program": " python3 ", "args": args, "timeout_secs": 5}));

        let text = "\"5\"\r\n\t{\"a\": null}\u{0}é🦊```json\ntrue\n``` ";
        let sent = json!({"path": "a", "content": text}).to_string();
        for wrapped in [serde_json::to_string(&sent).unwrap(), sent] {
            let args = corrected(&WriteFileTool.parameters_schema(), &wrapped).map_or(Value::Null, |(args, _)| args);
            assert!(args.is_null() || args["content"] == text);
        }
        let sent = json!({"path": "a", "old_text": text, "new_text": "5", "replace_all": "true"});
        let (fixed, _) = corrected(&EditFileTool.parameters_schema(), &sent.to_string()).unwrap();
        assert_eq!(fixed, json!({"path": "a", "old_text": text, "new_text": "5", "replace_all": true}));
    }

    #[test]
    fn a_file_that_a_server_took_for_json_is_text_again() {
        let schema = WriteFileTool.parameters_schema();
        let written = |content: &str| {
            let (args, note) = corrected(&schema, &format!(r#"{{"path": "a.json", "content": {content}}}"#)).unwrap();
            assert!(note.contains("content is text, not JSON"), "{note}");
            args["content"].as_str().unwrap().to_string()
        };
        assert_eq!((written("12"), written("1.50"), written("true")), ("12".into(), "1.50".into(), "true".into()));
        let sent = r#"{"name": "demo \"x\\", "b":[1, {"z": null}],"a": {}, "list": [ ], "text": "a, {b}: [c] é"}"#;
        let wanted = r#"{
  "name": "demo \"x\\",
  "b": [
    1,
    {
      "z": null
    }
  ],
  "a": {},
  "list": [],
  "text": "a, {b}: [c] é"
}"#;
        assert_eq!(written(sent), wanted);
        assert_eq!(written(wanted), wanted);
        assert_eq!(corrected(&schema, r#"{"path": "a", "content": null}"#), None);
        assert_eq!(corrected(&EditFileTool.parameters_schema(), r#"{"path": "a", "old_text": 5, "new_text": "6"}"#), None);
    }

    #[test]
    fn many_corrections_are_counted_and_the_note_goes_under_the_result() {
        let steps: Vec<Value> = (0..7).map(|n| json!({"title": n.to_string(), "done": "true"})).collect();
        let asked = call(&json!({"steps": steps}).to_string());
        let ready = ReadyCall::corrected(&asked, &list_schema());
        let result = ready.with_note("Done.".into());
        assert!(result.starts_with(&format!("Done.\n{NOTE_START} steps[0].done is true, not text; ")), "{result}");
        assert!(result.ends_with("steps[3].done is true, not text; and 3 more like these. Send them like this next time.]\n"), "{result}");
    }
}
