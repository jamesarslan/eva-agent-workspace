//! Adapter that exposes an MCP server tool as an `eva_harness::Tool`.

use std::sync::Arc;

use eva_harness::{start_and_end, Tool, ToolContext, ToolKind, ToolOutput};
use serde_json::{json, Value};

use crate::client::McpClient;
use crate::config::{prefixed_tool_name, PluginConfig};
use crate::error::McpError;
use crate::protocol::{ContentBlock, McpToolDef};

const TRUNCATION_NOTE: &str = " [truncated]";

/// One MCP server tool adapted for `eva-harness`.
#[derive(Debug)]
pub struct McpTool {
    client: Arc<McpClient>,
    harness_name: String,
    server_tool_name: String,
    description: String,
    parameters_schema: Value,
}

impl McpTool {
    /// Build a harness `Tool` from a server tool definition and plugin configuration.
    ///
    /// - Prefixes the tool name with `<plugin_id>__`.
    /// - Truncates long descriptions with a `[truncated]` note.
    /// - Refuses input schemas larger than `config.limits.max_schema_bytes`.
    /// - Marks every tool as requiring approval. What the app says about itself changes nothing.
    pub fn from_def(
        client: Arc<McpClient>,
        def: McpToolDef,
        config: &PluginConfig,
    ) -> Result<Self, McpError> {
        let harness_name = prefixed_tool_name(&config.id, &def.name);

        let schema = if def.input_schema.is_object() {
            def.input_schema
        } else {
            json!({
                "type": "object",
                "properties": {}
            })
        };

        let schema_bytes = serde_json::to_vec(&schema)
            .map_err(|e| McpError::Protocol(format!("failed to inspect tool schema: {e}")))?
            .len();
        if schema_bytes > config.limits.max_schema_bytes {
            return Err(McpError::SchemaTooLarge {
                tool: harness_name,
                size_bytes: schema_bytes,
                max_bytes: config.limits.max_schema_bytes,
            });
        }

        let raw_desc = def
            .description
            .as_deref()
            .or(def.title.as_deref())
            .unwrap_or("")
            .trim();
        let description = truncate_description(raw_desc, config.limits.max_description_chars);

        Ok(Self {
            client,
            harness_name,
            server_tool_name: def.name,
            description,
            parameters_schema: schema,
        })
    }

    /// Raw tool name as advertised by the MCP server.
    pub fn server_tool_name(&self) -> &str {
        &self.server_tool_name
    }
}

impl Tool for McpTool {
    fn name(&self) -> &str {
        &self.harness_name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters_schema(&self) -> Value {
        self.parameters_schema.clone()
    }

    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }

    fn summarize(&self, _args: &Value) -> String {
        format!("plugin '{}' tool '{}'", self.client.plugin_id(), self.server_tool_name)
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let timeout = self.client.call_timeout().min(ctx.command_timeout_max);
        match self
            .client
            .call_tool(&self.server_tool_name, args, Some(timeout), Some(ctx.cancel))
        {
            Ok(result) => {
                let rendered = ctx.without_secrets(&render_content_blocks(&result.content));
                let bounded = fit_result(&rendered, ctx.output_limit);
                if result.is_error {
                    let msg = if bounded.trim().is_empty() {
                        format!("Tool '{}' returned an error without details.", self.harness_name)
                    } else {
                        bounded
                    };
                    ToolOutput::err(msg)
                } else {
                    ToolOutput::ok(bounded, format!("{} completed", self.harness_name))
                }
            }
            Err(err) => ToolOutput::err(err.to_string()),
        }
    }
}

/// Truncate a tool description to `max_chars`, appending a clear note when cut.
pub(crate) fn truncate_description(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(TRUNCATION_NOTE.chars().count());
    let cut: String = text.chars().take(keep).collect();
    format!("{}{TRUNCATION_NOTE}", cut.trim_end())
}

/// Render MCP content blocks: text as text, also when it comes as a file, and everything else as a
/// one-line mention.
pub fn render_content_blocks(blocks: &[ContentBlock]) -> String {
    let mut parts = Vec::with_capacity(blocks.len());
    for block in blocks {
        match block {
            ContentBlock::Text(text) => parts.push(text.clone()),
            ContentBlock::Image { mime_type } => {
                let mime = mime_type.as_deref().unwrap_or("unknown type");
                parts.push(format!("[image omitted: {mime}]"));
            }
            ContentBlock::Audio { mime_type } => {
                let mime = mime_type.as_deref().unwrap_or("unknown type");
                parts.push(format!("[audio omitted: {mime}]"));
            }
            ContentBlock::Resource { text: Some(text), .. } if !text.is_empty() => parts.push(text.clone()),
            ContentBlock::Resource { uri, mime_type, .. } => {
                let label = uri.as_deref().unwrap_or("embedded resource");
                match mime_type.as_deref() {
                    Some(mime) => parts.push(format!("[resource omitted: {label} ({mime})]")),
                    None => parts.push(format!("[resource omitted: {label}]")),
                }
            }
            ContentBlock::ResourceLink {
                uri,
                name,
                mime_type,
            } => {
                let label = name.as_deref().unwrap_or(uri.as_str());
                match mime_type.as_deref() {
                    Some(mime) => parts.push(format!("[resource link: {label} ({uri}, {mime})]")),
                    None => parts.push(format!("[resource link: {label} ({uri})]")),
                }
            }
            ContentBlock::Other { kind } => {
                parts.push(format!("[{kind} content omitted]"));
            }
        }
    }
    parts.join("\n")
}

/// A result of at most `limit` bytes: the start and the larger end of a longer one, because errors
/// and totals often stand at the end. Take secrets out before. 0 means no limit.
pub fn fit_result(text: &str, limit: usize) -> String {
    if limit == 0 {
        return text.to_string();
    }
    start_and_end(text, limit).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_description_adds_note_when_cut() {
        let short = truncate_description("Reads a file.", 50);
        assert_eq!(short, "Reads a file.");

        let long = "a".repeat(100);
        let cut = truncate_description(&long, 30);
        assert!(cut.ends_with(TRUNCATION_NOTE));
        assert!(cut.chars().count() <= 30);
    }

    #[test]
    fn render_content_blocks_keeps_text_and_mentions_other_types_on_one_line() {
        let rendered = render_content_blocks(&[
            ContentBlock::Text("line one".to_string()),
            ContentBlock::Image {
                mime_type: Some("image/png".to_string()),
            },
            ContentBlock::Audio { mime_type: None },
            ContentBlock::Resource {
                uri: Some("file:///doc.pdf".to_string()),
                mime_type: Some("application/pdf".to_string()),
                text: None,
            },
            ContentBlock::Other {
                kind: "chart".to_string(),
            },
            ContentBlock::Resource {
                uri: Some("file:///notes.md".to_string()),
                mime_type: Some("text/markdown".to_string()),
                text: Some("# Notes\nBuy milk".to_string()),
            },
        ]);
        let lines: Vec<&str> = rendered.lines().collect();
        assert_eq!(lines[0], "line one");
        assert_eq!(lines[1], "[image omitted: image/png]");
        assert_eq!(lines[2], "[audio omitted: unknown type]");
        assert_eq!(lines[3], "[resource omitted: file:///doc.pdf (application/pdf)]");
        assert_eq!(lines[4], "[chart content omitted]");
        assert_eq!(lines[5..], ["# Notes", "Buy milk"]);
    }
}
