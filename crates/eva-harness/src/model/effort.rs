//! Effort levels that a server refuses. Not every server says which ones its model takes, and an
//! answer at the model's own level is better than none.

use serde_json::Value;

use crate::context::too_long_reason;
use crate::error::HarnessError;

/// Whether `err` says that the `reasoning_effort` in `body` is not taken.
pub(super) fn is_refused(err: &HarnessError, body: &Value) -> bool {
    let HarnessError::ModelHttp { status, body: text } = err else { return false };
    if body.get("reasoning_effort").is_none() || too_long_reason(err).is_some() {
        return false;
    }
    let text = text.to_ascii_lowercase();
    // OpenRouter passes the level on under another name.
    let named = ["reasoning_effort", "reasoning.effort"].iter().any(|name| text.contains(name));
    match status {
        // Ollama calls it a think value or a reasoning value.
        400 | 422 => named || text.contains("think value") || text.contains("reasoning value"),
        // llama.cpp before November 2026 passes on what the template of the model says.
        500 => named,
        _ => false,
    }
}
