//! OpenAI-compatible JSON Schema normalization for local inference servers (such as `llama.cpp`).
//!
//! Many MCP and plugin tool definitions emit JSON Schema Draft-07 / 2020-12 boolean subschemas
//! (for example `"additionalProperties": true`, `"items": true`, or `"properties": {"x": true}`).
//! Local `llama.cpp` / Qwen tool-call grammars expect subschemas to be JSON objects and crash on
//! bare booleans. [`normalize_tool_schema_for_openai`] converts boolean subschemas recursively
//! (`true` -> `{}`, `false` -> `{"not": {}}`) while leaving non-schema boolean keywords untouched.

use serde_json::{Map, Value};

/// Recursively normalize boolean JSON subschemas in-place for OpenAI-compatible tool definitions:
/// - `true` -> `{}`
/// - `false` -> `{"not": {}}`
///
/// Only converts booleans appearing in subschema positions (root, `properties`,
/// `patternProperties`, `$defs`, `definitions`, `dependentSchemas`, `additionalProperties`,
/// `additionalItems`, `items`, `prefixItems`, `contains`, `propertyNames`, `not`, `if`/`then`/`else`,
/// `unevaluatedProperties`, `unevaluatedItems`, `anyOf`, `oneOf`, `allOf`). Non-schema boolean
/// keywords such as `nullable`, `uniqueItems`, `readOnly`, `default`, `const`, or `enum` values
/// are preserved untouched.
pub fn normalize_tool_schema_for_openai(schema: &mut Value) {
    match schema {
        Value::Bool(true) => {
            *schema = Value::Object(Map::new());
        }
        Value::Bool(false) => {
            let mut not_obj = Map::new();
            not_obj.insert("not".to_string(), Value::Object(Map::new()));
            *schema = Value::Object(not_obj);
        }
        Value::Object(map) => {
            for key in [
                "properties",
                "patternProperties",
                "$defs",
                "definitions",
                "dependentSchemas",
            ] {
                if let Some(Value::Object(entries)) = map.get_mut(key) {
                    for sub in entries.values_mut() {
                        normalize_tool_schema_for_openai(sub);
                    }
                }
            }

            for key in [
                "additionalProperties",
                "additionalItems",
                "contains",
                "propertyNames",
                "not",
                "if",
                "then",
                "else",
                "unevaluatedProperties",
                "unevaluatedItems",
            ] {
                if let Some(sub) = map.get_mut(key) {
                    normalize_tool_schema_for_openai(sub);
                }
            }

            if let Some(items) = map.get_mut("items") {
                match items {
                    Value::Array(arr) => {
                        for sub in arr.iter_mut() {
                            normalize_tool_schema_for_openai(sub);
                        }
                    }
                    other => normalize_tool_schema_for_openai(other),
                }
            }

            for key in ["anyOf", "oneOf", "allOf", "prefixItems"] {
                if let Some(Value::Array(arr)) = map.get_mut(key) {
                    for sub in arr.iter_mut() {
                        normalize_tool_schema_for_openai(sub);
                    }
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalizes_boolean_subschemas_recursively_in_all_schema_positions() {
        let mut schema = json!({
            "type": "object",
            "properties": {
                "anything": true,
                "never": false,
                "nested": {
                    "type": "object",
                    "additionalProperties": true,
                    "properties": {
                        "list": {
                            "type": "array",
                            "items": true
                        },
                        "tuple": {
                            "type": "array",
                            "items": [true, false, { "type": "string" }]
                        }
                    }
                },
                "union": {
                    "anyOf": [true, { "type": "number" }, false]
                },
                "exclusive": {
                    "oneOf": [false, { "type": "string" }]
                },
                "combined": {
                    "allOf": [true, { "type": "object", "additionalProperties": false }]
                }
            },
            "additionalProperties": false,
            "$defs": {
                "Open": true,
                "Closed": false
            }
        });

        normalize_tool_schema_for_openai(&mut schema);

        assert_eq!(schema["properties"]["anything"], json!({}));
        assert_eq!(schema["properties"]["never"], json!({ "not": {} }));
        assert_eq!(schema["properties"]["nested"]["additionalProperties"], json!({}));
        assert_eq!(
            schema["properties"]["nested"]["properties"]["list"]["items"],
            json!({})
        );
        assert_eq!(
            schema["properties"]["nested"]["properties"]["tuple"]["items"],
            json!([{}, { "not": {} }, { "type": "string" }])
        );
        assert_eq!(
            schema["properties"]["union"]["anyOf"],
            json!([{}, { "type": "number" }, { "not": {} }])
        );
        assert_eq!(
            schema["properties"]["exclusive"]["oneOf"],
            json!([{ "not": {} }, { "type": "string" }])
        );
        assert_eq!(
            schema["properties"]["combined"]["allOf"],
            json!([{}, { "type": "object", "additionalProperties": { "not": {} } }])
        );
        assert_eq!(schema["additionalProperties"], json!({ "not": {} }));
        assert_eq!(schema["$defs"]["Open"], json!({}));
        assert_eq!(schema["$defs"]["Closed"], json!({ "not": {} }));
    }

    #[test]
    fn normalizes_top_level_boolean_schemas() {
        let mut s_true = json!(true);
        normalize_tool_schema_for_openai(&mut s_true);
        assert_eq!(s_true, json!({}));

        let mut s_false = json!(false);
        normalize_tool_schema_for_openai(&mut s_false);
        assert_eq!(s_false, json!({ "not": {} }));
    }

    #[test]
    fn leaves_normal_schemas_and_non_schema_booleans_untouched() {
        let original = json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "Search term",
                    "nullable": true,
                    "readOnly": false
                },
                "flag": {
                    "type": "boolean",
                    "default": true,
                    "enum": [true, false]
                },
                "tags": {
                    "type": "array",
                    "uniqueItems": true,
                    "items": { "type": "string" }
                }
            },
            "required": ["query"]
        });

        let mut schema = original.clone();
        normalize_tool_schema_for_openai(&mut schema);
        assert_eq!(schema, original);
    }
}
