#![forbid(unsafe_code)]
//! In-memory rendering from data. No input can name a file, URL, recipient or program.

use serde_json::{json, Value};

/// A ready-to-use file with a fixed, safe suggested name.
#[derive(Debug)]
pub struct Rendered {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub filename: &'static str,
}

pub const GUIDE: &str = "Create a PNG chart, table, simple illustration or PDF from data. Use one object with kind, title (1-96 characters), optional note (320), and only the fields for that kind. \
chart: labels (1-24 short strings), values (matching numbers), optional unit. \
table: columns (1-8 short headings), rows (1-40 arrays of matching short cells). \
pdf: text (up to 16000 characters) and/or columns and rows as for table (up to 160 rows). \
picture: shapes (1-96), drawn in order on a 1000 by 700 canvas, origin top left. \
Each shape has type, x, y, color (#RRGGBB). Add w,h for rect, r for circle (x,y is center), x2,y2 for line, or short text for text. Keep the whole shape in bounds. \
Use plain text without emoji. No paths, links to assets, commands or markup.";

pub fn schema() -> Value {
    let string = json!({"type":"string"});
    let number = json!({"type":"number"});
    json!({
        "type":"object", "additionalProperties": false, "required":["kind","title"],
        "properties":{
            "kind":{"type":"string","enum":["chart","table","picture","pdf"]},
            "title":string, "note":string, "unit":string, "text":string,
            "labels":{"type":"array","items":string},
            "values":{"type":"array","items":number},
            "columns":{"type":"array","items":string},
            "rows":{"type":"array","items":{"type":"array","items":string}},
            "shapes":{"type":"array","items":{
                "type":"object","additionalProperties":false,"required":["type","x","y","color"],
                "properties":{
                    "type":{"type":"string","enum":["rect","circle","line","text"]},
                    "x":number,"y":number,"w":number,"h":number,"r":number,
                    "x2":number,"y2":number,"text":string,"color":string
                }
            }}
        }
    })
}

mod layout;
mod paper;
mod picture;
#[cfg(test)]
mod tests;

use damascene_fonts_roboto::ROBOTO_REGULAR;
use serde::Deserialize;
use ttf_parser::Face;

#[derive(Deserialize)]
struct Spec {
    title: String,
    #[serde(default)]
    note: String,
    #[serde(flatten)]
    content: Content,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Content {
    Chart {
        labels: Vec<String>,
        values: Vec<serde_json::Number>,
        #[serde(default)]
        unit: String,
    },
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<Cell>>,
    },
    Picture {
        shapes: Vec<picture::Shape>,
    },
    Pdf {
        #[serde(default)]
        text: String,
        #[serde(default)]
        columns: Vec<String>,
        #[serde(default)]
        rows: Vec<Vec<Cell>>,
    },
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Cell {
    Text(String),
    Number(serde_json::Number),
}

fn bounded(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= max
}

/// Reject malformed, oversized or unprintable input instead of silently omitting data.
pub fn render(spec: &Value) -> Result<Rendered, String> {
    // Limit the input before allocating any typed rows, shapes or image pixels.
    let mut buffer = vec![0u8; 64 * 1024];
    let mut remaining = buffer.as_mut_slice();
    serde_json::to_writer(&mut remaining, spec)
        .map_err(|_| "Use less than 64 KiB of visual data.")?;
    let unused = remaining.len();
    let mut spec: Spec = serde_json::from_slice(&buffer[..buffer.len() - unused])
        .map_err(|_| "Check the visual kind and its fields. Use only the fields for one kind.")?;
    if !bounded(&spec.title, 96) || spec.note.chars().count() > 320 {
        return Err("Use a title of 1 to 96 characters and a note of at most 320.".into());
    }
    spec.title = spec.title.split_whitespace().collect::<Vec<_>>().join(" ");
    let font = Face::parse(ROBOTO_REGULAR, 0).map_err(|_| "Could not read the built-in font.")?;
    let pages = layout::pages(&font, &spec)?;
    let png = |name, shapes: &[picture::Shape]| {
        picture::encode(&font, &pages[0], shapes).map(|bytes| (name, "image/png", bytes))
    };
    let (filename, mime, bytes) = match &spec.content {
        Content::Pdf { .. } => (
            "document.pdf",
            "application/pdf",
            paper::encode(&font, &pages)?,
        ),
        Content::Chart { .. } => png("chart.png", &[])?,
        Content::Table { .. } => png("table.png", &[])?,
        Content::Picture { shapes } => png("picture.png", shapes)?,
    };
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("This file exceeds 8 MiB. Please simplify it.".into());
    }
    Ok(Rendered {
        bytes,
        mime,
        filename,
    })
}
