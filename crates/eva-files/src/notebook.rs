//! A Jupyter notebook as text: every cell with what it printed. Pictures it drew come along.

use base64::Engine as _;
use serde_json::Value;

use crate::read::{Picture, Shown};
use crate::{image_type, IMAGE_BYTES};

/// Pictures of one notebook that are shown, the last ones.
const PICTURES: usize = 4;
/// The longest output of one cell. A log or a table can be endless.
const OUTPUT: usize = 8 * 1024;

/// The notebook in `text`, or `None` when it is no notebook.
pub(crate) fn notebook(text: &str) -> Option<Shown> {
    let book: Value = serde_json::from_str(text).ok()?;
    book.get("nbformat")?;
    let cells = book["cells"].as_array().or_else(|| book["worksheets"][0]["cells"].as_array())?;
    let mut out = String::new();
    let mut pictures = Vec::new();
    for (at, cell) in cells.iter().enumerate() {
        let number = at + 1;
        let kind = cell["cell_type"].as_str().unwrap_or("code");
        let source = joined(if cell["source"].is_null() { &cell["input"] } else { &cell["source"] });
        out.push_str(&format!("--- Cell {number}, {kind} ---\n{}\n", source.trim_end()));
        for output in cell["outputs"].as_array().into_iter().flatten() {
            let said = printed(output);
            let said = said.trim_end();
            if !said.trim().is_empty() {
                let shown = crate::first_lines(said, OUTPUT);
                let more = if shown.len() < said.len() { "\n(The rest of this output is left out.)" } else { "" };
                out.push_str(&format!("--- Output of cell {number} ---\n{}{more}\n", shown.trim_end()));
            }
            if let Some(bytes) = drawn(output) {
                out.push_str(&format!("--- Output of cell {number}: a picture ---\n"));
                if let Some(mime) = image_type(&bytes).filter(|_| bytes.len() <= IMAGE_BYTES) {
                    pictures.push(Picture { name: format!("picture of cell {number}"), mime, bytes });
                }
            }
        }
    }
    let left_out = pictures.len().saturating_sub(PICTURES);
    pictures.drain(..left_out);
    Some(Shown { what: "notebook", text: out, pictures, ..Shown::default() })
}

/// A text in a notebook is one string or a list of lines.
fn joined(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(lines) => lines.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

fn printed(output: &Value) -> String {
    match output["output_type"].as_str() {
        Some("error" | "pyerr") => {
            let lines: Vec<&str> = output["traceback"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let whole = without_colours(&lines.join("\n"));
            if whole.trim().is_empty() { format!("{}: {}", text(&output["ename"]), text(&output["evalue"])) } else { whole }
        }
        Some("stream") => without_colours(&joined(&output["text"])),
        // A picture has a line such as "<Figure size 640x480>", which says nothing.
        _ if drawn(output).is_some() => String::new(),
        _ => joined(if output["data"]["text/plain"].is_null() { &output["text"] } else { &output["data"]["text/plain"] }),
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn drawn(output: &Value) -> Option<Vec<u8>> {
    let data = ["image/png", "image/jpeg"].iter().find_map(|mime| Some(&output["data"][*mime]).filter(|v| !v.is_null()))?;
    let packed: String = joined(data).chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(packed).ok()
}

/// Tracebacks are written with the colours of a terminal.
fn without_colours(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\u{1b}[") {
        out.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        rest = after.find(|c: char| c.is_ascii_alphabetic()).map_or("", |end| &after[end + 1..]);
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_notebook_is_its_cells_with_what_they_printed_and_drew() {
        let png = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nrest");
        let book = json!({"nbformat": 4, "cells": [
            {"cell_type": "markdown", "source": ["# Sales\n", "By month"]},
            {"cell_type": "code", "source": "plot(x)", "outputs": [
                {"output_type": "stream", "name": "stdout", "text": ["one\n", "two\n"]},
                {"output_type": "display_data", "data": {"text/plain": "<Figure size 640x480>", "image/png": png}},
                {"output_type": "execute_result", "data": {"text/plain": ["42"]}},
                {"output_type": "error", "ename": "KeyError", "evalue": "'a'", "traceback": ["\u{1b}[0;31mKeyError\u{1b}[0m: 'a'"]},
            ]},
        ]});
        let shown = notebook(&book.to_string()).unwrap();
        assert_eq!(
            shown.text,
            "--- Cell 1, markdown ---\n# Sales\nBy month\n--- Cell 2, code ---\nplot(x)\n--- Output of cell 2 ---\none\ntwo\n\
             --- Output of cell 2: a picture ---\n--- Output of cell 2 ---\n42\n--- Output of cell 2 ---\nKeyError: 'a'\n"
        );
        assert_eq!((shown.pictures.len(), shown.pictures[0].mime), (1, "image/png"));
        assert!(notebook("{\"cells\": []}").is_none(), "another JSON file stays as it is");
    }
}
