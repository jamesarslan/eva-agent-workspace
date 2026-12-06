//! Lightweight JSON Schema validation for tool arguments.

use serde_json::Value;

/// Validate `value` against a JSON Schema subset used by tool definitions.
///
/// Supports `type`, `required`, `properties`, `additionalProperties`, `items`,
/// `enum`, `minimum`, and `maximum`. Returns a plain-English error message when
/// the value does not fit the schema.
pub fn validate(schema: &Value, value: &Value) -> Result<(), String> {
    validate_at(schema, value, "")
}

fn validate_at(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    let Some(schema_obj) = schema.as_object() else {
        return Ok(());
    };

    if let Some(expected_type) = schema_obj.get("type").and_then(Value::as_str) {
        if !matches_type(expected_type, value) {
            return Err(format!(
                "{}expected {expected_type}, got {}",
                prefix(path),
                json_type_name(value)
            ));
        }
    }

    if let Some(allowed) = schema_obj.get("enum").and_then(Value::as_array) {
        if !allowed.iter().any(|candidate| candidate == value) {
            return Err(format!("{}value is not one of the allowed options", prefix(path)));
        }
    }

    if let Some(min) = schema_obj.get("minimum").and_then(Value::as_f64) {
        if let Some(actual) = value.as_f64() {
            if actual < min {
                return Err(format!("{}must be at least {min}, got {actual}", prefix(path)));
            }
        }
    }

    if let Some(max) = schema_obj.get("maximum").and_then(Value::as_f64) {
        if let Some(actual) = value.as_f64() {
            if actual > max {
                return Err(format!("{}must be at most {max}, got {actual}", prefix(path)));
            }
        }
    }

    if let Some(obj) = value.as_object() {
        if let Some(required) = schema_obj.get("required").and_then(Value::as_array) {
            for req in required {
                if let Some(key) = req.as_str() {
                    if !obj.contains_key(key) {
                        return Err(format!("{}missing required field '{key}'", prefix(path)));
                    }
                }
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
                validate_at(prop_schema, field_val, &child_path)?;
            } else if forbid_extra {
                return Err(format!("{}unexpected field '{key}'", prefix(path)));
            }
        }
    }

    if let Some(arr) = value.as_array() {
        if let Some(item_schema) = schema_obj.get("items") {
            for (idx, item) in arr.iter().enumerate() {
                let child_path = if path.is_empty() {
                    format!("[{idx}]")
                } else {
                    format!("{path}[{idx}]")
                };
                validate_at(item_schema, item, &child_path)?;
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
