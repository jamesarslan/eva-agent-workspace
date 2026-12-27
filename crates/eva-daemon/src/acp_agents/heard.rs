//! What an agent says in a turn, for the page and for the saved reply.
use std::collections::HashMap;
use std::time::Instant;

use eva_acp::{Call, Event};
use serde_json::Value;

use crate::db::ToolUsageRecord;
use crate::harness_chat::{record_tool_usage, DeltaSink};
use crate::router::Progress;

/// Results that are kept to find the pictures and files of the turn, and the length of each.
const RESULTS: usize = 32;
const RESULT: usize = 4_096;

pub(crate) struct Heard<'a> {
    /// The agent and its model, as the page names them.
    pub label: String,
    pub answer: String,
    pub tools_used: Vec<ToolUsageRecord>,
    pub tools_used_omitted: u32,
    pub tool_outputs: Vec<String>,
    thinking: bool,
    started: HashMap<String, (String, Instant)>,
    name: fn(&Call) -> &'static str,
    progress: Progress<'a>,
    on_delta: DeltaSink<'a>,
}

impl<'a> Heard<'a> {
    pub(crate) fn new(label: String, name: fn(&Call) -> &'static str, progress: Progress<'a>, on_delta: DeltaSink<'a>) -> Self {
        Self { label, answer: String::new(), tools_used: Vec::new(), tools_used_omitted: 0, tool_outputs: Vec::new(), thinking: false, started: HashMap::new(), name, progress, on_delta }
    }

    /// Whether any step began. Then the turn may have changed something already.
    pub(crate) fn did_something(&self) -> bool { !self.started.is_empty() || !self.tools_used.is_empty() || self.tools_used_omitted > 0 }

    fn say(&mut self, text: &str) {
        self.answer.push_str(text);
        (self.on_delta)(text);
    }

    pub(crate) fn take(&mut self, event: &Event) {
        match event {
            Event::Thought(_) => {
                if !std::mem::replace(&mut self.thinking, true) { (self.progress)("thinking", "Thinking…", Some(&self.label)); }
                return;
            }
            Event::Text(text) => self.say(text),
            Event::Started(call) => {
                // What it says before a step and after it are two paragraphs.
                if !self.answer.is_empty() && !self.answer.ends_with("\n\n") { self.say(if self.answer.ends_with('\n') { "\n" } else { "\n\n" }); }
                let title = title_of(call);
                (self.progress)("tools", &title, Some(&self.label));
                self.started.insert(call.id.clone(), (title, Instant::now()));
            }
            Event::Changed(call) => if let Some((title, _)) = self.started.get_mut(&call.id) { *title = title_of(call); },
            Event::Finished(call) => {
                let (title, took) = self.started.remove(&call.id).map_or_else(|| (title_of(call), 0), |(_, at)| (title_of(call), at.elapsed().as_millis() as u64));
                let failed = call.failed();
                if !failed && self.tool_outputs.len() < RESULTS {
                    let mut said = String::new();
                    for part in [&call.output, &call.content] { words_of(part, &mut said, 0); }
                    if !said.trim().is_empty() { self.tool_outputs.push(said.trim().chars().take(RESULT).collect()); }
                }
                let step = ToolUsageRecord { allowed: false, name: (self.name)(call).into(), summary: title.clone(), duration_ms: took, failed };
                record_tool_usage(&mut self.tools_used, &mut self.tools_used_omitted, step);
                (self.progress)(crate::activity::finished_stage(failed), &title, Some(&self.label));
            }
            _ => return,
        }
        self.thinking = false;
    }
}

pub(crate) fn title_of(call: &Call) -> String {
    let said = [Some(call.title.as_str()), call.input["description"].as_str(), call.input["command"].as_str()];
    super::one_line(said.into_iter().flatten().find(|text| !text.trim().is_empty()).unwrap_or("Running command"), 300)
}

/// The text in a result, wherever the agent put it.
pub(crate) fn words_of(value: &Value, out: &mut String, depth: usize) {
    if depth > 4 || out.len() >= 2 * RESULT { return; }
    match value {
        Value::String(text) if !text.trim().is_empty() => {
            if !out.is_empty() { out.push('\n'); }
            out.push_str(text);
        }
        Value::Array(all) => all.iter().for_each(|one| words_of(one, out, depth + 1)),
        Value::Object(map) => for key in ["text", "content", "output", "stdout", "result", "path", "file_path"] {
            if let Some(one) = map.get(key) { words_of(one, out, depth + 1); }
        },
        _ => {}
    }
}
