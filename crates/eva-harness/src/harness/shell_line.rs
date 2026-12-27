//! Where `run_command` becomes `run_shell` for the model, and back. See [`crate::tools::shell`].

use std::borrow::Cow;

use serde_json::Value;

use super::core_set::WEB_TOOLS;
use super::teaching::append_usage_hint;
use super::Harness;
use crate::instructions::PromptSize;
use crate::message::{Message, ModelReply, ToolCall};
use crate::repair::ReadyCall;
use crate::schema;
use crate::tool::{Tool, ToolSpec};
use crate::tools::command::{state_times, RUN_COMMAND_NAME};
use crate::tools::core_texts::core_spec;
use crate::tools::shell::{
    as_command, run_shell_spec_for, run_shell_usage_hint, to_command, with_lines, RUN_SHELL_NAME,
};

impl Harness {
    /// The name by which the model knows a tool.
    pub(super) fn known_as<'a>(&self, tool: &'a str) -> &'a str {
        if self.shell_line && tool == RUN_COMMAND_NAME { RUN_SHELL_NAME } else { tool }
    }

    fn is_line(&self, tool: &str) -> bool {
        self.known_as(tool) != tool
    }

    /// The tool as the model gets it: with the short text of `core` and the times the owner set.
    pub(super) fn offered_spec(&self, tool: &dyn Tool, size: PromptSize) -> ToolSpec {
        let core = self.config.tuning.core;
        let mut spec = if self.is_line(tool.name()) {
            run_shell_spec_for(if core { PromptSize::Compact } else { size })
        } else {
            let size = if core && WEB_TOOLS.contains(&tool.name()) { PromptSize::Compact } else { size };
            core.then(|| core_spec(tool)).flatten().unwrap_or_else(|| tool.spec_for(size))
        };
        state_times(&mut spec, self.config.command_timeout, self.config.command_timeout_max);
        spec
    }

    /// The arguments that the model was asked for, and how to use the tool.
    pub(super) fn known_usage<'a>(&self, tool: &'a dyn Tool) -> (Value, Option<&'a str>) {
        let hint = if self.is_line(tool.name()) { Some(run_shell_usage_hint()) } else { tool.usage_hint() };
        (self.offered_spec(tool, PromptSize::Full).parameters_schema, hint)
    }

    /// What is wrong with the arguments, in the words of the tool that the model has. `None` when
    /// they fit.
    pub(super) fn refusal(&self, tool: &dyn Tool, args: &Value, max_chars: usize) -> Option<String> {
        let (schema, hint) = self.known_usage(tool);
        if !self.is_line(tool.name()) {
            return schema::refusal(tool.name(), &schema, args, hint, max_chars);
        }
        // A line that fits was turned into the command it stands for before.
        let wrong = schema::validate(&tool.parameters_schema(), args).err()?;
        schema::refusal(tool.name(), &schema, args, hint, max_chars).or_else(|| {
            let why = to_command(args).err().unwrap_or(wrong);
            Some(append_usage_hint(format!("Invalid arguments for {}: {why}", tool.name()), hint))
        })
    }

    /// The request as the model gets it, after everything else was done to it.
    pub(super) fn with_known_names<'v>(&self, request: Cow<'v, [Message]>) -> Cow<'v, [Message]> {
        if !self.shell_line {
            return request;
        }
        let mut request = request.into_owned();
        with_lines(&mut request);
        Cow::Owned(request)
    }

    /// The reply as everybody but the model gets it, before anything is done with it.
    pub(super) fn with_own_names(&self, mut reply: ModelReply) -> ModelReply {
        if self.shell_line {
            reply.tool_calls = reply.tool_calls.into_iter().map(as_command).collect();
        }
        reply
    }

    /// The call under the names of Eva, with harmless mistakes corrected where that is on.
    pub(super) fn understood<'a>(&self, asked: &'a ToolCall, schema: &Value) -> ReadyCall<'a> {
        let correct = if self.config.tuning.repair_arguments { ReadyCall::corrected } else { ReadyCall::renamed };
        let call = correct(asked, schema);
        if self.is_line(&asked.name) { call.map(as_command) } else { call }
    }
}
