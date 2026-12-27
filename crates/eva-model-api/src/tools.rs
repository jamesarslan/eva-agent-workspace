//! The tools of a request.

use eva_harness::ToolSpec;
use serde::Serialize;
use serde_json::value::{to_raw_value, RawValue};
use serde_json::{json, Value};

use crate::Service;

#[derive(Serialize)]
struct Claude<'a> {
    name: &'a str,
    description: &'a str,
    input_schema: Value,
    /// The arguments come as they are written, and not all at once at their end. A long file would
    /// be minutes of silence otherwise. The harness checks them against the schema in any case.
    eager_input_streaming: bool,
}

#[derive(Serialize)]
struct Gpt<'a> {
    r#type: &'static str,
    name: &'a str,
    description: &'a str,
    parameters: Value,
    /// Strict schemas may leave nothing optional, and the tools of plugins do.
    strict: bool,
}

/// The name under which a ChatGPT plan gets the tools. It takes no function on its own.
pub(crate) const GROUP: &str = "eva";

#[derive(Serialize)]
struct Group<'a> {
    r#type: &'static str,
    name: &'static str,
    description: &'static str,
    tools: Vec<Gpt<'a>>,
}

/// The tools as `service` takes them. `None` when there are none.
pub(crate) fn listed(service: Service, tools: &[ToolSpec]) -> Option<Box<RawValue>> {
    if tools.is_empty() {
        return None;
    }
    let list = match service {
        Service::Anthropic => {
            let tool = |t: &'_ ToolSpec| schema(&t.parameters_schema);
            to_raw_value(&tools.iter().map(|t| Claude {
                name: &t.name, description: &t.description, input_schema: tool(t), eager_input_streaming: true,
            }).collect::<Vec<_>>())
        }
        Service::OpenAi => to_raw_value(&functions(tools)),
        Service::ChatGptPlan => to_raw_value(&[Group {
            r#type: "namespace", name: GROUP, description: "The tools of this conversation.", tools: functions(tools),
        }]),
    };
    list.ok()
}

fn functions(tools: &[ToolSpec]) -> Vec<Gpt<'_>> {
    tools.iter().map(|t| Gpt {
        r#type: "function", name: &t.name, description: &t.description, parameters: schema(&t.parameters_schema), strict: false,
    }).collect()
}

/// Both services want an object without a choice at its top. A plugin may offer one there. The
/// harness checks a call against the whole schema and says what is wrong with it.
fn schema(own: &Value) -> Value {
    let mut schema = own.clone();
    let Some(fields) = schema.as_object_mut() else { return json!({ "type": "object", "properties": {} }) };
    fields.retain(|name, _| !matches!(name.as_str(), "anyOf" | "oneOf" | "allOf" | "not" | "enum"));
    fields.insert("type".into(), "object".into());
    fields.entry("properties").or_insert_with(|| json!({}));
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_service_gets_its_own_form() {
        let tools = [ToolSpec {
            name: "find".into(),
            description: "Finds.".into(),
            parameters_schema: json!({ "anyOf": [{ "required": ["a"] }], "properties": { "a": { "anyOf": [{ "type": "string" }] } } }),
        }];
        let sent = |service| serde_json::from_str::<Value>(listed(service, &tools).unwrap().get()).unwrap();
        let object = json!({ "type": "object", "properties": { "a": { "anyOf": [{ "type": "string" }] } } });
        assert_eq!(sent(Service::Anthropic), json!([
            { "name": "find", "description": "Finds.", "input_schema": object, "eager_input_streaming": true }]));
        assert_eq!(sent(Service::OpenAi), json!([
            { "type": "function", "name": "find", "description": "Finds.", "parameters": object, "strict": false }]));
        assert_eq!(sent(Service::ChatGptPlan), json!([{ "type": "namespace", "name": "eva", "description": "The tools of this conversation.",
            "tools": sent(Service::OpenAi) }]));
        assert_eq!(schema(&json!(true)), json!({ "type": "object", "properties": {} }));
        assert!(listed(Service::OpenAi, &[]).is_none());
    }
}
