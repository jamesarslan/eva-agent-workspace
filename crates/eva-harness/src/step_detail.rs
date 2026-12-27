//! All that was kept of one step: what the tool was given, what came out, and the lines it changed.

use std::path::Path;

use serde_json::Value;

use crate::kept::{Kept, KeptRow};
use crate::saved_outputs::{file_name, outputs_folder};
use crate::{HarnessError, Message, Session};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StepDetail {
    pub tool: String,
    pub arguments: Value,
    pub output: String,
    /// Lines of the output that were not kept.
    pub cut: usize,
    pub rows: Vec<KeptRow>,
    /// Changed lines that were not kept.
    pub more: usize,
}

impl StepDetail {
    /// The step with this call in the session of this file. `None` when nothing of it is there.
    pub fn of(session_file: &Path, call: &str) -> Result<Option<Self>, HarnessError> {
        let (rows, more) = Kept::beside(session_file).rows(call).unwrap_or_default();
        let mut found = (!rows.is_empty()).then(|| Self { rows, more, ..Self::default() });
        if !session_file.is_file() {
            return Ok(found);
        }
        let session = Session::load_file(session_file)?;
        for (number, message) in session.messages().iter().enumerate() {
            match message {
                Message::Assistant { tool_calls, .. } => {
                    for asked in tool_calls.iter().filter(|asked| asked.id == call) {
                        let step = found.get_or_insert_default();
                        (step.tool, step.arguments) = (asked.name.clone(), serde_json::from_str(&asked.arguments).unwrap_or_default());
                    }
                }
                Message::Tool { tool_call_id, content, .. } if tool_call_id == call => {
                    let step = found.get_or_insert_default();
                    let whole = std::fs::read_to_string(outputs_folder(session_file).join(file_name(number))).ok();
                    // Another conversation can have had a message with this number.
                    let whole = whole.filter(|whole| left_out(content) > 0 && content.lines().next().is_none_or(|first| whole.starts_with(first)));
                    step.output = whole.unwrap_or_else(|| content.to_string());
                    step.cut = left_out(&step.output);
                }
                _ => {}
            }
        }
        Ok(found)
    }
}

/// How many lines a shortened output says it is missing.
fn left_out(output: &str) -> usize {
    let missing = |line: &str| -> Option<usize> {
        let (_, lines) = line.strip_prefix("[eva: ")?.split_once(" bytes left out here (line")?;
        let Some((first, rest)) = lines.strip_prefix("s ").and_then(|lines| lines.split_once('-')) else { return Some(1) };
        Some((rest.split(' ').next()?.parse::<usize>().ok()? + 1).saturating_sub(first.parse().ok()?))
    };
    output.lines().filter_map(missing).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortened_output_says_how_many_lines_are_missing() {
        assert_eq!(left_out("a\n[eva: 9000 bytes left out here (lines 31-1234 of 1300), call read_file]\nb"), 1204);
        assert_eq!(left_out("[eva: 9000 bytes left out here (line 3 of 4)]\n[eva: 10 bytes left out here (lines 8-9 of 9)]"), 3);
        assert_eq!(left_out("nothing [eva: 9000 bytes left out here"), 0);
    }
}
