//! `core`: which tools the model sees from the start, and which wait behind `load_tools`.

use super::teaching::TOOLS_WITH_OWN_ERRORS;
use super::Harness;
use crate::session::Session;
use crate::tool::ToolSpec;
use crate::tools::ask_user::ASK_USER_NAME;
use crate::tools::load_tools::{load_tools_spec_naming, LOAD_TOOLS_NAME};
use crate::tools::todo::UPDATE_TODO_NAME;

/// The tools for work in a folder, next to one that runs commands. `list_dir` as well: a command
/// can show a folder too, but local models load it first in most tasks. That takes one more step,
/// and the server reads the whole request again.
const FILE_TOOLS: &[&str] = &["read_file", "write_file", "edit_file", "search_files", "list_dir"];

/// The tools that run a program or a line the model writes.
pub(super) const COMMAND_TOOLS: &[&str] = &["run_command", "run_shell"];

/// Every request for something new or outside the folder needs these, where the caller has them.
pub(super) const WEB_TOOLS: &[&str] = &["read_page", "search_web"];

/// The names of the waiting tools may take one part in this many of the window.
const NAMES_SHARE: usize = 50;

impl Harness {
    /// Whether `core` chooses the tools. It is for sessions that work in a folder. A caller with
    /// a `load_tools` of its own leaves no way to load ours, so nothing is held back from it.
    pub(super) fn has_core_set(&self) -> bool {
        self.config.tuning.core
            && self.find_always_tool(LOAD_TOOLS_NAME).is_none()
            && self.tools.iter().any(|tool| FILE_TOOLS.contains(&tool.name()))
    }

    /// Whether `core` or a small window holds the tool `name` back until the model loads it.
    pub(super) fn is_outside_core(&self, name: &str, session: &Session) -> bool {
        if let Some(small) = self.small(session) {
            return name != LOAD_TOOLS_NAME
                && self.has_tool(name)
                && !small.tools.iter().any(|tool| tool == name)
                && !self.is_loaded(name, session);
        }
        self.has_core_set()
            && self.has_tool(name)
            && !session.loaded_tools().contains(name)
            && !self.is_core(name, session)
    }

    fn is_core(&self, name: &str, session: &Session) -> bool {
        FILE_TOOLS.contains(&name)
            || COMMAND_TOOLS.contains(&name)
            || WEB_TOOLS.contains(&name)
            || name == "task"
            // There only while a person can answer.
            || name == ASK_USER_NAME
            // The caller tells the model to use it.
            || self.callers_prompt(session).is_some_and(|prompt| prompt.contains(name))
            || self.standing_notes.iter().any(|note| note.contains(name))
    }

    /// The tools of the harness itself that this session has.
    pub(super) fn own_tools(&self) -> Vec<&'static str> {
        let has = [(ASK_USER_NAME, self.question_gate.is_some()), (UPDATE_TODO_NAME, self.todo_enabled)];
        has.into_iter().filter(|(name, has)| *has && self.find_always_tool(name).is_none()).map(|(name, _)| name).collect()
    }

    /// Whether the session has the tool `name`, shown or waiting.
    pub(super) fn has_tool(&self, name: &str) -> bool {
        self.find_always_tool(name).is_some()
            || self.find_listed_tool(name).is_some()
            || self.own_tools().contains(&name)
    }

    /// `load_tools` for the core set, unless everything is there already.
    pub(super) fn core_load_tools(&self, session: &Session) -> Option<ToolSpec> {
        let waiting = self.loadable_tool_names(session);
        let max_tokens = self.effective_budget(session).window_tokens / NAMES_SHARE;
        (!waiting.is_empty()).then(|| load_tools_spec_naming(&waiting, max_tokens))
    }

    /// Say how to get a waiting tool when Eva's own answer to a failed call tells to use it.
    pub(super) fn with_way_to_waiting_tools(&self, session: &Session, tool: &str, mut answer: String) -> String {
        let waiting = self.loadable_tool_names(session);
        let tells_to_use = |name: &str| ["use", "Use", "call"].iter().any(|verb| answer.contains(&format!("{verb} {name}")));
        let named = if self.has_core_set() && TOOLS_WITH_OWN_ERRORS.contains(&tool) {
            waiting.into_iter().find(|name| tells_to_use(name))
        } else {
            waiting.into_iter().find(|name| *name == "write_file" && tool == "edit_file" && answer.contains("use write_file"))
        };
        if let Some(name) = named {
            answer.push_str(&format!(" Call load_tools with {{\"names\": [\"{name}\"]}} first."));
        }
        answer
    }
}
