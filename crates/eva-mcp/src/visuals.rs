//! A self-contained battery shared by stdio and HTTP. The caller gets the
//! bytes, even on a different machine. No path, account or file service needed.

use crate::{
    McpResourceContents, McpToolDef, ServerContentBlock, ServerToolResult, ToolAnnotations,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;

pub const NAME: &str = "eva_create_visual";
pub const PURPOSE: &str = "Create a PNG chart, schedule, drawing or PDF from data when useful. Returns the attachment here without sending it anywhere.";

pub fn definition() -> McpToolDef {
    let title = Some("Make a chart, picture or PDF".to_owned());
    McpToolDef {
        name: NAME.into(),
        title: title.clone(),
        description: Some(format!("{PURPOSE} {}", eva_visuals::GUIDE)),
        input_schema: eva_visuals::schema(),
        annotations: Some(ToolAnnotations {
            title,
            read_only_hint: Some(true),
            destructive_hint: Some(false),
            idempotent_hint: Some(true),
            open_world_hint: Some(false),
        }),
    }
}

pub fn reply(args: &Value) -> ServerToolResult {
    let rendered = match eva_visuals::render(args) {
        Ok(file) => file,
        Err(reason) => return ServerToolResult::error_text(reason),
    };
    inline(rendered)
}

pub fn image_definition() -> McpToolDef {
    let title = Some("Generate an AI image".to_owned());
    McpToolDef {
        name: eva_images::NAME.into(),
        title: title.clone(),
        description: Some(eva_images::GUIDE.into()),
        input_schema: eva_images::schema(),
        annotations: Some(ToolAnnotations {
            title,
            read_only_hint: Some(false),
            destructive_hint: Some(false),
            idempotent_hint: Some(false),
            open_world_hint: Some(true),
        }),
    }
}

pub fn image_reply(data: &std::path::Path, args: &Value) -> ServerToolResult {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    match eva_images::generate(data, eva_images::Audience::Mcp, args, &cancel) {
        Ok(image) => inline(image),
        Err(reason) => ServerToolResult::error_text(reason),
    }
}

fn inline(rendered: eva_visuals::Rendered) -> ServerToolResult {
    let data = STANDARD.encode(&rendered.bytes);
    let binary = if rendered.mime == "image/png" {
        ServerContentBlock::Image {
            data,
            mime_type: rendered.mime.into(),
        }
    } else {
        ServerContentBlock::Resource {
            resource: McpResourceContents::blob(
                format!("eva://visuals/{}", rendered.filename),
                rendered.mime,
                data,
            ),
        }
    };
    let mut result = ServerToolResult::text(format!(
        "Created {} ({} bytes).",
        rendered.filename,
        rendered.bytes.len()
    ));
    result.content.push(binary);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn visual_replies_are_inline_and_cannot_name_an_input_or_destination() {
        let doc = json!({"title":"Study","kind":"pdf","text":"Three hours."});
        let png = json!({"title":"Study","kind":"chart","labels":["Mon"],"values":[3]});
        for (spec, mime, header) in [
            (doc.clone(), "application/pdf", b"%PDF-".as_slice()),
            (png, "image/png", b"\x89PNG".as_slice()),
        ] {
            let result = reply(&spec);
            assert!(!result.is_error, "{result:?}");
            let (kind, data) = match &result.content[1] {
                ServerContentBlock::Image { mime_type, data } => {
                    (mime_type.as_str(), data.as_str())
                }
                ServerContentBlock::Resource { resource } => (
                    resource.mime_type.as_deref().unwrap(),
                    resource.blob.as_deref().unwrap(),
                ),
                _ => panic!("missing inline content"),
            };
            assert_eq!(kind, mime);
            assert!(STANDARD.decode(data).unwrap().starts_with(header));
        }
        for extra in ["path", "recipient", "url"] {
            let mut bad = doc.clone();
            bad[extra] = json!("other");
            assert!(reply(&bad).is_error);
        }
    }
}
