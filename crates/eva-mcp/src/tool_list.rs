//! What a model reads about the tools of a plugin when everything about them is too long.

use serde_json::{json, Value};

use crate::protocol::McpToolDef;

/// How many characters say what a tool does, from the best to the shortest list. 0: only its name.
const WIDTHS: [usize; 3] = [120, 60, 0];

/// Room kept for the line that counts what is missing.
const COUNT_ROOM: usize = 48;

/// Stands where a line cannot say in short what an argument takes.
const LOOK: &str = "…";
/// A longer name of an argument is a text of somebody else, and half of it is no name.
const LONGEST_NAME: usize = 64;
/// Objects in objects that a line writes out.
const DEEPEST: usize = 2;
const ALL_SHOWN: &str = "Each line is a call with all its arguments. With ? you may leave one out. Where … stands, load that tool by its name in \"tool\" first.";
const SOME_SHOWN: &str = "A line with ( ) shows all arguments already, unless … stands there. With ? you may leave one out.";

/// The tools of `plugin` in at most about `limit` bytes: one line each, with the arguments of as many
/// as there is room for, and `usage` says how to see the rest of one. A single tool gets its
/// arguments listed by name instead.
pub fn short_tool_list(plugin: &str, tools: &[&McpToolDef], limit: usize, usage: &str) -> Value {
    if let [tool] = tools {
        return outline(plugin, tool, limit);
    }
    let list = |lines: Vec<String>, usage: &str| json!({ "plugin": plugin, "tool_count": tools.len(), "tools": lines, "usage": usage });
    let room = |usage: &str| limit.saturating_sub(list(Vec::new(), usage).to_string().len());
    let call = |tool: &McpToolDef, width| line(&format!("{}({})", tool.name, arguments(&tool.input_schema, 0)), what_it_does(tool), width);
    let calls = |width| tools.iter().map(|tool| call(tool, width)).collect::<Vec<_>>();
    if let Some(all) = WIDTHS.into_iter().map(calls).find(|lines| size(lines) <= room(ALL_SHOWN)) {
        return list(all, ALL_SHOWN);
    }
    let lines = |width| tools.iter().map(|tool| line(&tool.name, what_it_does(tool), width)).collect::<Vec<_>>();
    let some_shown = format!("{usage} {SOME_SHOWN}");
    for width in &WIDTHS[1..] {
        let mut some = lines(*width);
        let Some(mut left) = room(&some_shown).checked_sub(size(&some)) else { continue };
        let before = left;
        for (line, tool) in some.iter_mut().zip(tools) {
            let whole = call(tool, *width);
            let more = size(std::slice::from_ref(&whole)) - size(std::slice::from_ref(line));
            if more <= left {
                left -= more;
                *line = whole;
            }
        }
        if left < before {
            return list(some, &some_shown);
        }
    }
    let room = room(usage);
    let best = WIDTHS.into_iter().map(lines).find(|lines| size(lines) <= room);
    list(best.unwrap_or_else(|| as_many_as_fit(lines(0), room, "tools")), usage)
}

/// The arguments an object takes, those it needs first: `path: string, lines?: number[]`.
fn arguments(schema: &Value, depth: usize) -> String {
    let needed = |name: &str| schema["required"].as_array().is_some_and(|names| names.iter().any(|field| field == name));
    let mut fields: Vec<_> = schema["properties"].as_object().into_iter().flatten().collect();
    fields.sort_by_key(|(name, _)| !needed(name));
    let mut all: Vec<String> = fields
        .into_iter()
        .map(|(name, takes)| {
            let is_name = name.len() <= LONGEST_NAME && !name.contains(char::is_whitespace);
            format!("{}{}: {}", if is_name { name } else { LOOK }, if needed(name) { "" } else { "?" }, kind(takes, depth))
        })
        .collect();
    // More rules about which arguments belong together.
    if ["anyOf", "oneOf", "allOf", "not", "if", "$ref"].iter().any(|rule| schema.get(rule).is_some()) {
        all.push(LOOK.into());
    }
    all.join(", ")
}

/// What an argument takes, in the shortest form that is still true.
fn kind(schema: &Value, depth: usize) -> String {
    let has = |name: &str| schema.get(name).is_some();
    if ["allOf", "not", "if", "$ref", "const", "prefixItems", "patternProperties"].into_iter().any(has) {
        return LOOK.into();
    }
    let one_of = |kinds: Vec<String>| if kinds.iter().any(|kind| kind.contains(LOOK)) { LOOK.into() } else { kinds.join("|") };
    if let Some(ways) = schema["anyOf"].as_array().or(schema["oneOf"].as_array()) {
        let is_only_that = !["type", "properties", "enum"].into_iter().any(has);
        return if is_only_that { one_of(ways.iter().map(|way| kind(way, depth)).collect()) } else { LOOK.into() };
    }
    if let Some(values) = schema["enum"].as_array() {
        let values = values.iter().map(|value| value.as_str().map_or_else(|| value.to_string(), |text| shorten(text, usize::MAX)));
        return Some(values.collect::<Vec<_>>().join("|")).filter(|all| all.len() <= 120).unwrap_or_else(|| LOOK.into());
    }
    match &schema["type"] {
        Value::Array(types) => one_of(types.iter().map(|one| kind(&json!({ "type": one }), depth)).collect()),
        Value::String(name) if name == "array" => match kind(&schema["items"], depth) {
            many if many.contains('|') && !many.starts_with('{') => format!("({many})[]"),
            one => format!("{one}[]"),
        },
        _ if has("properties") && depth < DEEPEST => format!("{{{}}}", arguments(schema, depth + 1)),
        _ if has("properties") || schema["additionalProperties"].is_object() => LOOK.into(),
        Value::String(name) if ["string", "number", "integer", "boolean", "null", "object"].contains(&name.as_str()) => name.clone(),
        _ => "any".into(),
    }
}

/// One tool whose input schema does not fit: its arguments with their types, without a schema
/// that ends in the middle.
fn outline(plugin: &str, tool: &McpToolDef, limit: usize) -> Value {
    let mut list = json!({
        "plugin": plugin,
        "tools": [{ "name": tool.name, "description": shorten(what_it_does(tool), limit / 4), "arguments": [] }],
        "usage": "The input schema of this tool is too long to show here, so its arguments are only listed by name and type."
    });
    let room = limit.saturating_sub(list.to_string().len());
    let required = tool.input_schema["required"].as_array().cloned().unwrap_or_default();
    let arguments = tool.input_schema["properties"].as_object().into_iter().flatten().map(|(name, schema)| {
        let kind = schema["type"].as_str().unwrap_or("any type");
        let needed = if required.iter().any(|field| field == name) { ", required" } else { "" };
        format!("{name}: {kind}{needed}")
    });
    list["tools"][0]["arguments"] = json!(as_many_as_fit(arguments.collect(), room, "arguments"));
    list
}

fn what_it_does(tool: &McpToolDef) -> &str {
    tool.description.as_deref().or(tool.title.as_deref()).unwrap_or_default()
}

fn line(name: &str, text: &str, width: usize) -> String {
    let text = shorten(text, width);
    if text.is_empty() { name.to_string() } else { format!("{name}: {text}") }
}

/// `text` on one line, cut after a word when it has more than `width` characters.
fn shorten(text: &str, width: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some((end, _)) = text.char_indices().nth(width) else { return text };
    let kept = &text[..end];
    let kept = kept.rfind(' ').map_or(kept, |word_end| &kept[..word_end]);
    if kept.is_empty() { String::new() } else { format!("{kept}…") }
}

/// What the lines take as a JSON list.
fn size(lines: &[String]) -> usize {
    lines.iter().map(|line| json!(line).to_string().len() + 1).sum()
}

fn as_many_as_fit(mut lines: Vec<String>, room: usize, what: &str) -> Vec<String> {
    if size(&lines) <= room {
        return lines;
    }
    let all = lines.len();
    while !lines.is_empty() && size(&lines) + COUNT_ROOM > room {
        lines.pop();
    }
    lines.push(format!("({} more {what} are not listed here)", all - lines.len()));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(name: &str, description: &str, input_schema: Value) -> McpToolDef {
        serde_json::from_value(json!({ "name": name, "description": description, "inputSchema": input_schema })).unwrap()
    }

    fn many(count: usize) -> Vec<McpToolDef> {
        let text = "Read \"one\" item\n  from the shared list, with everything that belongs to it. ".repeat(4);
        (0..count).map(|n| tool(&format!("read_item_{n}"), &text, json!({ "type": "object" }))).collect()
    }

    fn listed(tools: &[McpToolDef], limit: usize) -> Vec<String> {
        let list = short_tool_list("demo", &tools.iter().collect::<Vec<_>>(), limit, "Ask for one.");
        assert!(list.to_string().len() <= limit, "{limit}: {}", list.to_string().len());
        assert_eq!(&list["tool_count"], &json!(tools.len()));
        let lines: Vec<String> = serde_json::from_value(list["tools"].clone()).unwrap();
        let usage = match lines.iter().filter(|line| line.contains('(') && !line.contains("not listed")).count() {
            0 => "Ask for one.".to_string(),
            all if all == tools.len() => ALL_SHOWN.to_string(),
            _ => format!("Ask for one. {SOME_SHOWN}"),
        };
        assert_eq!(list["usage"], usage);
        lines
    }

    #[test]
    fn a_line_shows_how_to_call_a_tool_and_says_where_it_cannot() {
        let form = |schema: Value| arguments(&schema, 0);
        let text = json!({ "type": "string" });
        assert_eq!(form(json!({ "type": "object" })), "");
        assert_eq!(
            form(json!({ "required": ["url", "b"], "properties": { "a": { "type": "boolean" }, "b": { "enum": ["left", "right", 2] }, "url": text } })),
            "b: left|right|2, url: string, a?: boolean"
        );
        let field = json!({ "type": "object", "required": ["name"], "properties": { "name": text, "box": { "type": ["number", "null"] } } });
        assert_eq!(form(json!({ "properties": { "fields": { "type": "array", "items": field } } })), "fields?: {name: string, box?: number|null}[]");
        assert_eq!(form(json!({ "properties": { "ids": { "type": "array", "items": { "anyOf": [text, { "type": "null" }] } } } })), "ids?: (string|null)[]");
        // A name from elsewhere is a name, and no text for the model.
        for text in ["a\n b".to_string(), "Say_this_word_".repeat(5)] {
            assert_eq!(form(json!({ "properties": { text: {} } })), "…?: any");
        }
        for unclear in [
            json!({ "$ref": "#/$defs/x" }),
            json!({ "anyOf": [{ "required": ["a"] }], "properties": { "a": text } }),
            json!({ "anyOf": [text, { "allOf": [] }] }),
            json!({ "enum": ["word ".repeat(30)] }),
            json!({ "type": "object", "additionalProperties": text }),
        ] {
            assert_eq!(form(json!({ "properties": { "x": unclear } })), "x?: …", "{unclear}");
        }
        let deep = json!({ "properties": { "x": { "properties": { "x": { "properties": { "x": { "properties": { "x": text } } } } } } } });
        assert_eq!(form(deep), "x?: {x?: {x?: …}}");
        assert_eq!(form(json!({ "properties": { "x": text }, "oneOf": [] })), "x?: string, …");
    }

    #[test]
    fn as_many_tools_as_there_is_room_for_show_their_arguments() {
        let schema = json!({ "required": ["target"], "properties": { "target": { "type": "string" }, "button": { "enum": ["left", "right", "middle"] } } });
        let tools: Vec<McpToolDef> = (10..30).map(|n| tool(&format!("click_{n}"), "Click somewhere.", schema.clone())).collect();
        let all = listed(&tools, 3_000);
        assert_eq!(all[3], "click_13(target: string, button?: left|right|middle): Click somewhere.");
        let some = listed(&tools, 1_200);
        assert_eq!((some.len(), some[19].as_str()), (20, "click_29: Click somewhere."));
        assert!(some[0].starts_with("click_10(target") && some[0].ends_with("Click somewhere."), "{some:?}");
        // Even without what they do there is no room for one.
        assert_eq!(listed(&tools, 400)[0], "click_10");
    }

    #[test]
    fn a_line_says_less_before_a_tool_is_left_out() {
        let tools = many(40);
        let long = listed(&tools, 8_000);
        assert_eq!(long.len(), 40);
        assert!(long[7].starts_with("read_item_7(): Read \"one\" item from the shared list, with") && long[7].ends_with('…'), "{}", long[7]);
        let short = listed(&tools, 4_000);
        assert!(short.len() == 40 && short[7].len() < long[7].len() && short[7].contains(": Read"), "{}", short[7]);
        let names = listed(&tools, 1_000);
        assert_eq!((names.len(), names[39].as_str()), (40, "read_item_39()"));
        let some = listed(&tools, 500);
        let (count, shown) = some.split_last().unwrap();
        assert!(shown.len() > 10 && shown.len() < 40, "{some:?}");
        assert_eq!(*count, format!("({} more tools are not listed here)", 40 - shown.len()));
    }

    #[test]
    fn one_tool_with_a_huge_schema_is_shown_by_its_arguments() {
        let field = |kind: &str| json!({ "type": kind, "description": "words ".repeat(2_000) });
        let schema = json!({ "type": "object", "required": ["title"], "properties": { "title": field("string"), "blocks": field("array") } });
        let page = tool("create_page", "Create a page.", schema);
        let list = short_tool_list("demo", &[&page], 6_000, "");
        assert!(list.to_string().len() < 6_000);
        assert_eq!(list["tools"][0]["name"], "create_page");
        let mut arguments: Vec<String> = serde_json::from_value(list["tools"][0]["arguments"].clone()).unwrap();
        arguments.sort();
        assert_eq!(arguments, ["blocks: array", "title: string, required"]);
    }
}
