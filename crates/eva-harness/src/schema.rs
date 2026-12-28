//! Lightweight JSON Schema validation for tool arguments, and what a call that does not fit is told.

use serde_json::Value;

/// Validate `value` against a JSON Schema subset used by tool definitions.
///
/// Supports `type`, `required`, `properties`, `additionalProperties`, `items`,
/// `enum`, `minimum`, `maximum`, `minItems` and `maxItems`. Returns a plain-English error message when
/// the value does not fit the schema.
pub fn validate(schema: &Value, value: &Value) -> Result<(), String> {
    check(schema, value, "").map_err(|misfit| misfit.why)
}

/// Why a value does not fit its schema.
struct Misfit {
    why: String,
    /// Whether an argument is missing or not known, and not only a value wrong.
    names: bool,
}

impl From<String> for Misfit {
    fn from(why: String) -> Self {
        Self { why, names: false }
    }
}

/// What the model is told about a call of `tool` that does not fit, or `None` when it fits. When
/// the names are wrong, one answer lists every argument, so that the next call can be right.
/// `hint` shows how the tool is called. It is left out where it does not fit into `max_chars`
/// next to the list.
pub fn refusal(tool: &str, schema: &Value, args: &Value, hint: Option<&str>, max_chars: usize) -> Option<String> {
    let misfit = check(schema, args, "").err()?;
    let mut answer = format!("Invalid arguments for {tool}: {}.", misfit.why);
    let hint = hint.filter(|hint| !hint.is_empty());
    if !misfit.names {
        let Some(hint) = hint else { return Some(answer.trim_end_matches('.').to_string()) };
        return Some(format!("{answer} {hint}"));
    }
    let not_known = not_known(schema, args);
    if !not_known.is_empty() && !misfit.why.contains(NOT_KNOWN) {
        answer.push_str(&format!(" It does not take {}.", quoted(&not_known)));
    }
    let room = max_chars.saturating_sub(answer.chars().count());
    if let Some(list) = what_it_takes(tool, schema, room) {
        answer.push_str(&list);
    }
    let fits = |hint: &&str| answer.chars().count() + 1 + hint.chars().count() <= max_chars;
    if let Some(hint) = hint.filter(fits) {
        answer.push_str(&format!(" {hint}"));
    }
    Some(answer)
}

fn not_known<'a>(schema: &Value, args: &'a Value) -> Vec<&'a str> {
    let known = |name: &String| schema["additionalProperties"] != false || schema["properties"].get(name).is_some();
    args.as_object().into_iter().flatten().map(|(name, _)| name).filter(|name| !known(name)).map(String::as_str).collect()
}

/// `'a'`, `'a' and 'b'`, `'a', 'b' and 'c'`.
fn quoted(names: &[&str]) -> String {
    let names: Vec<String> = names.iter().map(|name| format!("'{name}'")).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// Every argument with its kind, the required ones first. Where they do not all fit into
/// `max_chars`, the number of the others is given.
fn what_it_takes(tool: &str, schema: &Value, max_chars: usize) -> Option<String> {
    let known = schema["properties"].as_object()?;
    let required: Vec<&str> = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let first = required.iter().filter_map(|name| Some(format!("{name} ({}, required)", kind(known.get(*name)?))));
    let others = known.iter().filter(|(name, _)| !required.contains(&name.as_str()));
    let all: Vec<String> = first.chain(others.map(|(name, wanted)| format!("{name} ({})", kind(wanted)))).collect();
    (1..=all.len()).rev().find_map(|count| {
        let more = match all.len() - count {
            0 => String::new(),
            left_out => format!(" and {left_out} more"),
        };
        let list = format!(" {tool} takes: {}{more}.", all[..count].join(", "));
        (list.chars().count() <= max_chars).then_some(list)
    })
}

/// A word or a few for what an argument holds.
fn kind(wanted: &Value) -> String {
    match &wanted["type"] {
        Value::String(kind) if kind == "array" => match &wanted["items"] {
            items if items["properties"].is_object() => {
                let names: Vec<&str> = items["properties"].as_object().into_iter().flatten().map(|(name, _)| name.as_str()).collect();
                format!("array of {{{}}}", names.join(", "))
            }
            items => items["type"].as_str().map_or_else(|| "array".to_string(), |kind| format!("array of {kind}s")),
        },
        Value::String(kind) => kind.clone(),
        Value::Array(kinds) => kinds.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" or "),
        _ => "any value".to_string(),
    }
}

const NOT_KNOWN: &str = "unexpected field";

fn check(schema: &Value, value: &Value, path: &str) -> Result<(), Misfit> {
    let Some(schema_obj) = schema.as_object() else {
        return Ok(());
    };

    if let Some(branches) = schema_obj
        .get("anyOf")
        .or_else(|| schema_obj.get("oneOf"))
        .and_then(Value::as_array)
    {
        if branches.iter().any(|branch| check(branch, value, path).is_ok()) {
            return Ok(());
        }
        return match branches.first() {
            Some(first) => check(first, value, path),
            None => Ok(()),
        };
    }

    if let Some(types) = schema_obj.get("type").and_then(Value::as_array) {
        if !types.iter().filter_map(Value::as_str).any(|ty|matches_type(ty,value)) {
            return Err(format!("{}expected one of {}, got {}", prefix(path), Value::Array(types.clone()), json_type_name(value)).into());
        }
    }
    if let Some(expected_type) = schema_obj.get("type").and_then(Value::as_str) {
        if !matches_type(expected_type, value) {
            return Err(format!(
                "{}expected {expected_type}, got {}",
                prefix(path),
                json_type_name(value)
            )
            .into());
        }
    }

    if let Some(allowed) = schema_obj.get("enum").and_then(Value::as_array) {
        if !allowed.iter().any(|candidate| candidate == value) {
            return Err(format!("{}value is not one of the allowed options", prefix(path)).into());
        }
    }

    if let Some(min) = schema_obj.get("minimum").and_then(Value::as_f64) {
        if let Some(actual) = value.as_f64() {
            if actual < min {
                return Err(format!("{}must be at least {min}, got {actual}", prefix(path)).into());
            }
        }
    }

    if let Some(max) = schema_obj.get("maximum").and_then(Value::as_f64) {
        if let Some(actual) = value.as_f64() {
            if actual > max {
                return Err(format!("{}must be at most {max}, got {actual}", prefix(path)).into());
            }
        }
    }

    if let Some(obj) = value.as_object() {
        if let Some(required) = schema_obj.get("required").and_then(Value::as_array) {
            let missing: Vec<&str> = required.iter().filter_map(Value::as_str).filter(|key| !obj.contains_key(*key)).collect();
            if !missing.is_empty() {
                let fields = if missing.len() == 1 { "field" } else { "fields" };
                let why = format!("{}missing required {fields} {}", prefix(path), quoted(&missing));
                return Err(Misfit { why, names: true });
            }
        }

        let props = schema_obj.get("properties").and_then(Value::as_object);
        let forbid_extra = schema_obj
            .get("additionalProperties")
            .and_then(Value::as_bool)
            == Some(false);

        for (key, field_val) in obj {
            let child_path = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            if let Some(prop_schema) = props.and_then(|p| p.get(key)) {
                check(prop_schema, field_val, &child_path)?;
            } else if forbid_extra {
                return Err(Misfit { why: format!("{}{NOT_KNOWN} '{key}'", prefix(path)), names: true });
            }
        }
    }

    if let Some(arr) = value.as_array() {
        let least = schema_obj.get("minItems").and_then(Value::as_u64).unwrap_or(0);
        if (arr.len() as u64) < least {
            return Err(format!("{}must have at least {least}, got {}", prefix(path), arr.len()).into());
        }
        if let Some(max) = schema_obj.get("maxItems").and_then(Value::as_u64) {
            if arr.len() as u64 > max {
                return Err(format!("{}must have at most {max} items",prefix(path)).into());
            }
        }
        if let Some(item_schema) = schema_obj.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                let child_path = if path.is_empty() {
                    format!("[{idx}]")
                } else {
                    format!("{path}[{idx}]")
                };
                check(item_schema, item, &child_path)?;
            }
        }
    }

    Ok(())
}

fn prefix(path: &str) -> String {
    if path.is_empty() {
        String::new()
    } else {
        format!("field '{path}': ")
    }
}

fn matches_type(expected: &str, value: &Value) -> bool {
    match expected {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        "integer" => value.is_i64() || value.is_u64(),
        "number" => value.is_number(),
        _ => true,
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "to": {"type": "string"},
                "body": {"type": ["string", "null"]},
                "parts": {"type": "array", "items": {"type": "object", "properties": {"id": {"type": "integer"}, "name": {}}, "required": ["id"]}},
                "days": {"type": "array", "minItems": 1, "items": {"type": "integer"}},
                "any": {}
            },
            "required": ["to", "parts"],
            "additionalProperties": false
        })
    }

    fn told(args: Value, hint: Option<&str>, max_chars: usize) -> String {
        refusal("send", &schema(), &args, hint, max_chars).unwrap()
    }

    #[test]
    fn wrong_names_get_the_whole_list_once() {
        let list = "send takes: to (string, required), parts (array of {id, name}, required), any (any value), \
                    body (string or null), days (array of integers).";
        assert_eq!(told(json!({}), None, 500), format!("Invalid arguments for send: missing required fields 'to' and 'parts'. {list}"));
        assert_eq!(
            told(json!({"parts": [], "a": 1, "b": 2, "c": 3}), Some("Call send."), 500),
            format!("Invalid arguments for send: missing required field 'to'. It does not take 'a', 'b' and 'c'. {list} Call send.")
        );
        assert_eq!(
            told(json!({"to": "x", "parts": [], "a": 1}), None, 500),
            format!("Invalid arguments for send: unexpected field 'a'. {list}")
        );
        assert_eq!(
            told(json!({"to": "x", "parts": [{"name": 1}]}), None, 500),
            format!("Invalid arguments for send: field 'parts[0]': missing required field 'id'. {list}")
        );
        assert_eq!(refusal("send", &schema(), &json!({"to": "x", "parts": []}), None, 500), None);
    }

    #[test]
    fn a_wrong_value_gets_the_hint_and_a_small_room_whole_names() {
        assert_eq!(told(json!({"to": 1, "parts": []}), Some("Call send."), 500), "Invalid arguments for send: field 'to': expected string, got integer. Call send.");
        assert_eq!(told(json!({"to": 1, "parts": []}), None, 500), "Invalid arguments for send: field 'to': expected string, got integer");
        assert_eq!(told(json!({"to": "x", "parts": [], "days": []}), None, 500), "Invalid arguments for send: field 'days': must have at least 1, got 0");
        let small = told(json!({"to": "x"}), Some("Call send."), 140);
        assert_eq!(small, "Invalid arguments for send: missing required field 'parts'. send takes: to (string, required) and 4 more. Call send.");
        assert_eq!(told(json!({"to": "x"}), None, 60), "Invalid arguments for send: missing required field 'parts'.");
    }
}
