//! Whether the model on a server of this computer can call tools. Eva's work consists of tool
//! calls, so a person should know before the first task, and not from a strange answer.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde_json::{json, Value};

use crate::http::Transport;
use crate::probe::parse_json;

/// Why the tools of a model will not work, or not well.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToolTrouble {
    /// Ollama refuses every request with tools for this model.
    Refused { model: String },
    /// The chat template of the model has no place for tools. llama.cpp then describes them in a
    /// general way that the model was not trained on.
    NoTemplate { model: String },
}

impl fmt::Display for ToolTrouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolTrouble::Refused { model } => write!(
                f,
                "Ollama says that {model} cannot use tools. Without them it cannot read files, change them or run commands. Choose another model."
            ),
            ToolTrouble::NoTemplate { model } => write!(
                f,
                "The chat template of {model} does not support tools, so it may not read files, change them or run commands as it should. Another model will work better."
            ),
        }
    }
}

/// What the server of this `kind` at `root` says about the tools of `model`, without being sent a
/// prompt. `None` when nothing is wrong or it does not say.
pub(crate) fn tool_trouble(root: &str, kind: &str, model: &str, transport: &dyn Transport, limit: Duration) -> Option<ToolTrouble> {
    let ask = |method: &str, path: &str, body: Option<&[u8]>| {
        let reply = transport.request(method, &format!("{root}{path}"), &BTreeMap::new(), body, limit);
        parse_json(&reply.body).filter(|_| reply.status == 200)
    };
    match kind {
        "ollama" => {
            let question = json!({ "model": model }).to_string();
            let about = ask("POST", "/api/show", Some(question.as_bytes()))?;
            let can = about.get("capabilities")?.as_array()?;
            let tools = can.iter().any(|name| name == "tools");
            (!tools).then(|| ToolTrouble::Refused { model: model.to_string() })
        }
        "llamacpp" => {
            let props = ask("GET", "/props", None)?;
            let can = props.get("chat_template_caps")?;
            let missing = ["supports_tools", "supports_tool_calls"].iter().any(|name| can.get(*name) == Some(&Value::Bool(false)));
            missing.then(|| ToolTrouble::NoTemplate { model: model.to_string() })
        }
        _ => None,
    }
}
