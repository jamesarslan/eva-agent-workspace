//! A tool call that arrived as text. Usually the model server did not turn it into a real one.
//!
//! It is never run: nobody can tell whether the server left out or changed a part of it.

use serde_json::Value;

use super::progress::PATIENCE;
use super::thinking::strip_inline_thinking;
use crate::context::SUMMARY_START;
use crate::message::Message;
use crate::repair::inside_fence;
use crate::session::Session;
use crate::tool::ToolSpec;

const ASKED_AGAIN: &str =
    "The model wrote a tool call as text, so it did not run. Asking it to call the tool.";

/// What to look at when no call of the turn ever arrived as a real one.
const CHECK_THE_SERVER: &str =
    "The model server probably does not turn them into real calls. Check that tool calls are switched on there for this model, then ask again. llama.cpp needs --jinja and a chat template with tools. vLLM needs --enable-auto-tool-choice and the --tool-call-parser for this model.";

const WORK_IS_LEFT: &str = "The work may be unfinished. Ask again to let it go on.";

/// What a reply without a real call means.
pub(super) enum Heard {
    /// An answer, or anything else that is not a printed call.
    Answer,
    /// A printed call of this tool. The next request explains it to the model.
    PrintedCall { tool: String, warning: String },
    /// The explanations did not help. This is what the person gets as the answer.
    PrintedTooOften(String),
}

/// `earlier` are the messages before the reply.
pub(super) fn hear(earlier: &[Message], reply: &str, specs: &[ToolSpec]) -> Heard {
    let Some(tool) = called_in_text(reply, specs) else { return Heard::Answer };
    // Only this turn: a saved session can go on with another model server.
    let this_turn = || earlier.iter().rev().take_while(|message| !matches!(message, Message::User { .. }));
    let in_a_row = 1 + this_turn().take_while(|message| printed_call(message).is_some()).count();
    let ran = this_turn().any(|message| matches!(message, Message::Tool { .. }));
    let what_next = if ran { WORK_IS_LEFT } else { CHECK_THE_SERVER };
    if in_a_row >= PATIENCE {
        let what = format!("The model wrote its tool calls as text {in_a_row} times in a row, so they did not run.");
        return Heard::PrintedTooOften(format!("{what} {what_next}"));
    }
    let warning = match in_a_row {
        2 if !ran => format!("{ASKED_AGAIN} If this goes on, stop the turn. {CHECK_THE_SERVER}"),
        _ => ASKED_AGAIN.to_string(),
    };
    Heard::PrintedCall { tool, warning }
}

/// The tool that a reply calls in text only, when it is one of these.
pub(super) fn called_in_text(reply: &str, specs: &[ToolSpec]) -> Option<String> {
    printed_name(strip_inline_thinking(reply).trim()).filter(|name| specs.iter().any(|spec| spec.name == *name))
}

fn explanation(tool: &str) -> String {
    format!(
        "You wrote a call to {tool} as text, so it did not run. Call {tool} with a real tool call now. If you only wanted to show that text to the user, send it again with a sentence after it."
    )
}

/// Explain a call whose beginning is in an earlier reply that was cut off. [`explanations`] does
/// not see it.
pub(super) fn explain_rest(session: &mut Session, tool: &str) {
    if session.messages().last().is_some_and(|reply| printed_call(reply).is_none()) {
        session.add_note(explanation(tool));
    }
}

/// An explanation for each printed call that the model went on from, and the number of messages it
/// stands after. It is not saved, because the person did not say it, but every later request needs
/// it: many chat templates refuse two replies of the model in a row.
pub(super) fn explanations(session: &[Message], view: &[Message], specs: &[ToolSpec]) -> Vec<(usize, String)> {
    // Without tools the model cannot do better.
    let just_printed = !specs.is_empty() && session.last().is_some_and(|last| printed_call(last).is_some());
    (1..=view.len())
        .filter(|&after| match view.get(after) {
            Some(next) => matches!(next, Message::Assistant { .. }),
            None => just_printed,
        })
        .filter_map(|after| Some((after, explanation(&printed_call(&view[after - 1])?))))
        .collect()
}

/// The tool that this message calls in text only, when it ends with the call.
fn printed_call(message: &Message) -> Option<String> {
    match message {
        Message::Assistant { content, tool_calls, .. }
            if tool_calls.is_empty() && !content.starts_with(SUMMARY_START) =>
        {
            printed_name(strip_inline_thinking(content).trim())
        }
        _ => None,
    }
}

fn printed_name(reply: &str) -> Option<String> {
    if let Some((before, call)) = reply.rsplit_once("<tool_call>") {
        return name_in_tag(call).filter(|_| !inside_open_fence(before));
    }
    if let Some((before, call)) = reply.rsplit_once("[TOOL_CALLS]") {
        return name_after_marker(call.trim()).filter(|_| !inside_open_fence(before));
    }
    if let Some(at) = reply.rfind("<function=") {
        return name_in_function(without_end_tag(&reply[at..])).filter(|_| !inside_open_fence(&reply[..at]));
    }
    if let Some((before, call)) = reply.rsplit_once("invoke name=\"") {
        return name_in_invoke(call).filter(|_| !inside_open_fence(before));
    }
    name_in_json(inside_fence(reply).unwrap_or(reply))
}

/// `NAME"> … </invoke>`, where the tags can carry a prefix such as `atem:`.
fn name_in_invoke(call: &str) -> Option<String> {
    let (name, rest) = call.split_once("\">")?;
    let ends = ["invoke>", "function_calls>"].iter().any(|tag| rest.trim_end().ends_with(tag));
    ends.then(|| name.trim().to_string())
}

fn inside_open_fence(before: &str) -> bool {
    before.matches("```").count() % 2 == 1
}

/// Some servers leave out the end tag.
fn without_end_tag(call: &str) -> &str {
    let call = call.trim();
    call.strip_suffix("</tool_call>").unwrap_or(call).trim()
}

/// JSON, a function tag, or the name followed by keys and values.
fn name_in_tag(call: &str) -> Option<String> {
    let call = without_end_tag(call);
    if call.ends_with("</arg_value>") {
        return Some(call.split_once("<arg_key>")?.0.trim().to_string());
    }
    name_in_function(call).or_else(|| name_in_json(call))
}

/// `<function=NAME> … </function>`
fn name_in_function(call: &str) -> Option<String> {
    let (name, _) = call.strip_prefix("<function=")?.strip_suffix("</function>")?.split_once('>')?;
    Some(name.trim().to_string())
}

/// A JSON list of calls, or a name with JSON arguments.
fn name_after_marker(call: &str) -> Option<String> {
    name_in_json(call).or_else(|| {
        let (name, arguments) = call.split_at(call.find(['[', '{'])?);
        let arguments = arguments.strip_prefix("[ARGS]").unwrap_or(arguments);
        serde_json::from_str::<Value>(arguments).ok().filter(Value::is_object)?;
        Some(name.trim().to_string())
    })
}

/// One call in JSON, or a list of nothing but calls.
fn name_in_json(text: &str) -> Option<String> {
    match serde_json::from_str(text.trim()).ok()? {
        Value::Array(calls) => calls.iter().map(name_of_call).collect::<Option<Vec<_>>>()?.into_iter().next(),
        call => name_of_call(&call),
    }
}

/// The name in an object that has a name, arguments and nothing that a call does not have. The
/// description of a tool has a name and parameters too.
fn name_of_call(call: &Value) -> Option<String> {
    let fields = call.as_object()?;
    let known = ["id", "type", "name", "arguments", "parameters", "function"];
    if !fields.keys().all(|field| known.contains(&field.as_str())) {
        return None;
    }
    if let Some(inner) = fields.get("function").filter(|inner| inner.is_object()) {
        return name_of_call(inner);
    }
    let arguments = fields.get("arguments").or_else(|| fields.get("parameters"))?;
    if !arguments.is_object() && !arguments.is_string() {
        return None;
    }
    fields.get("name")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tool::Tool;
    use crate::tools::ReadFileTool;

    fn is_call(reply: &str) -> bool {
        called_in_text(reply, &[ReadFileTool.spec()]).is_some()
    }

    #[test]
    fn every_known_way_to_print_a_call_is_seen() {
        for reply in [
            r#"{"name": "read_file", "arguments": {"path": "a.txt"}}"#,
            r#"{"name": "read_file", "parameters": {"path": "a.txt"}}"#,
            r#"{"type": "function", "function": {"name": "read_file", "arguments": "{\"path\": \"a.txt\"}"}}"#,
            r#"[{"name": "read_file", "arguments": {"path": "a"}}, {"name": "run_command", "arguments": {}}]"#,
            "```json\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}\n```",
            "<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}\n</tool_call>",
            "I will look at the file.\n<tool_call>{\"name\": \"read_file\", \"arguments\": {}}",
            "<tool_call>\n<function=read_file>\n<parameter=path>\na.txt\n</parameter>\n</function>\n</tool_call>",
            "Let me look.\n<function=read_file>\n<parameter=path>\na.txt\n</parameter>\n</function>\n</tool_call>",
            "<tool_call>read_file\n<arg_key>path</arg_key>\n<arg_value>a.txt</arg_value>\n</tool_call>",
            "[TOOL_CALLS][{\"name\": \"read_file\", \"arguments\": {\"path\": \"a.txt\"}}]",
            "[TOOL_CALLS]read_file[ARGS]{\"path\": \"a.txt\"}",
            "[TOOL_CALLS]read_file{\"path\": \"a.txt\"}",
            "I look.\n<atem:function_calls>\n<atem:invoke name=\"read_file\">\n<atem:parameter name=\"path\">a.txt</atem:parameter>\n</atem:invoke>\n</atem:function_calls>",
            "<invoke name=\"read_file\"><parameter name=\"path\">a.txt</parameter></invoke>",
        ] {
            assert!(is_call(reply), "{reply}");
        }
    }

    #[test]
    fn a_summary_that_ends_with_a_call_is_not_a_printed_one() {
        let call = r#"<tool_call>{"name": "read_file", "arguments": {}}</tool_call>"#;
        let done = Message::assistant("Done.", None, Vec::new());
        for (reply, notes) in [(call.to_string(), 1), (format!("{SUMMARY_START}{call}"), 0)] {
            let request = [Message::user("Do it"), Message::assistant(reply, None, Vec::new()), done.clone()];
            assert_eq!(explanations(&[], &request, &[ReadFileTool.spec()]).len(), notes);
        }
    }

    #[test]
    fn answers_about_calls_are_answers() {
        for reply in [
            "",
            "The file says 9142.",
            "[1, 2]",
            r#"{"name": "demo", "arguments": {}}"#,
            r#"{"name": "read_file", "version": 2, "arguments": {}}"#,
            r#"{"name": "read_file", "description": "Read a file", "parameters": {"type": "object"}}"#,
            r#"{"name": "read_file"}"#,
            "Example:\n```json\n{\"name\": \"read_file\", \"arguments\": {}}\n```",
            "```json\n{\"name\": \"read_file\", \"arguments\": {}}\n```\nThis is how a call looks.",
            "```\n<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call>\n```",
            "```\n<tool_call>{\"name\": \"read_file\", \"arguments\": {}}",
            "<tool_call>{\"name\": \"read_file\", \"arguments\": {}}</tool_call> is how a call looks.",
            "<tool_call>{\"name\": \"read_file\", \"arguments\": {\"path\": \"a",
            "Models write [TOOL_CALLS] before a call to read_file.",
            "```\n<invoke name=\"read_file\"></invoke>\n```",
            "Some models begin a call with <invoke name=\"read_file\"> and nothing else.",
        ] {
            assert!(!is_call(reply), "{reply}");
        }
    }
}
