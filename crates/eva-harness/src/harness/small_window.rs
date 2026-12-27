//! What a session says and offers in a small window, where its whole prompt and every tool would
//! leave no room for the conversation.

use std::borrow::Cow;

use serde_json::Value;

use super::Harness;
use crate::instructions::PromptSize;
use crate::message::Message;
use crate::session::Session;
use crate::tool::ToolSpec;
use crate::tools::load_tools::{load_tools_spec_for, LOAD_TOOLS_NAME};

/// The short form of a session, for a window of [`PromptSize::Compact`]. Larger ones never see it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SmallWindow {
    /// Takes the place of the system prompt in the request. The session keeps the whole one.
    pub system_prompt: String,
    /// The tools that are there from the start. Every other one waits by its name.
    pub tools: Vec<String>,
    /// What the tools that wait are for. A tool that is not named here waits as well.
    pub waiting: Vec<WaitingTools>,
}

/// Tools for one kind of work, which wait together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WaitingTools {
    pub tools: Vec<String>,
    /// What they are for, in a few words. It stands beside their names.
    pub purpose: String,
    /// What the model has to know to use them. It is in the prompt while one of them is loaded.
    pub guide: String,
}

impl Harness {
    /// The short form, while the window of this session is small.
    pub(super) fn small(&self, session: &Session) -> Option<&SmallWindow> {
        self.config.small_window.as_ref().filter(|_| self.effective_prompt_size(session) == PromptSize::Compact)
    }

    /// Whether the tool `name` was loaded and is still there. In a small window it waits again when
    /// neither this message nor the one before it needed it.
    pub(super) fn is_loaded(&self, name: &str, session: &Session) -> bool {
        session.loaded_tools().contains(name) && (self.small(session).is_none() || needed_lately(name, session.messages()))
    }

    /// The messages with the system prompt that fits this window.
    pub(super) fn fitting_messages<'a>(&self, session: &'a Session) -> Cow<'a, [Message]> {
        let mut messages = self.messages_in_view(session);
        let Some(small) = self.small(session) else { return messages };
        if let Some(Message::System { content }) = messages.to_mut().first_mut() {
            *content = self.small_prompt(small, session).into();
        }
        messages
    }

    pub(super) fn small_prompt(&self, small: &SmallWindow, session: &Session) -> String {
        let mut prompt = small.system_prompt.trim_end().to_string();
        for group in &small.waiting {
            if !group.guide.is_empty() && group.tools.iter().any(|tool| self.has_tool(tool) && self.is_loaded(tool, session)) {
                prompt.push_str("\n\n");
                prompt.push_str(group.guide.trim());
            }
        }
        prompt
    }

    /// Say in `specs` which tools wait. A caller with a `load_tools` of its own keeps it, for both.
    pub(super) fn offer_waiting(&self, small: &SmallWindow, session: &Session, specs: &mut Vec<ToolSpec>) {
        let mut left = self.loadable_tool_names(session);
        if left.is_empty() {
            return;
        }
        let mut lines = Vec::new();
        for group in &small.waiting {
            let (here, others): (Vec<&str>, Vec<&str>) = left.iter().partition(|name| group.tools.iter().any(|tool| tool == *name));
            left = others;
            if !here.is_empty() {
                lines.push(if group.purpose.is_empty() { here.join(", ") } else { format!("{}: {}", here.join(", "), group.purpose) });
            }
        }
        if !left.is_empty() {
            lines.push(left.join(", "));
        }
        let more = lines.join("\n");
        match specs.iter_mut().find(|spec| spec.name == LOAD_TOOLS_NAME) {
            Some(own) => own.description = format!("{}\nIt also gets you more tools of your own for the next step:\n{more}", own.description),
            None => {
                let mut spec = load_tools_spec_for(PromptSize::Compact, None);
                spec.description = format!("Get more tools for your next step, by name:\n{more}");
                specs.push(spec);
            }
        }
    }

    /// Whether Eva answers this call of `load_tools`, and not a tool of the caller with that name.
    pub(super) fn loads_own_tools(&self, session: &Session, arguments: &str) -> bool {
        if self.find_always_tool(LOAD_TOOLS_NAME).is_none() {
            return self.small(session).is_some() || self.has_loadable_tools(self.effective_prompt_size(session));
        }
        self.small(session).is_some() && asked_names(arguments).iter().any(|name| name != LOAD_TOOLS_NAME && self.has_tool(name))
    }
}

/// The names in the arguments of a `load_tools` call.
fn asked_names(arguments: &str) -> Vec<String> {
    let parsed: Value = serde_json::from_str(arguments).unwrap_or_default();
    parsed["names"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect()
}

/// Whether the tool was loaded or used since the message before the newest one.
fn needed_lately(name: &str, messages: &[Message]) -> bool {
    let asked = messages.iter().enumerate().rev().filter(|(_, message)| message.begins_job());
    let start = asked.map(|(at, _)| at).nth(1).unwrap_or(0);
    messages[start..].iter().any(|message| match message {
        Message::Assistant { tool_calls, .. } => tool_calls
            .iter()
            .any(|call| call.name == name || call.name == LOAD_TOOLS_NAME && asked_names(&call.arguments).iter().any(|asked| asked == name)),
        _ => false,
    })
}
