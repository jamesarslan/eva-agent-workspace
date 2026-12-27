//! The model that the harness asks.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use eva_harness::{HarnessError, Message, Model, ModelReply, ToolSpec};

use crate::account::{self, ModelInfo};
use crate::conversation::{Conversation, Setup};
use crate::failure;
use crate::items;
use crate::pool::Servers;
use crate::program::SignIn;
use crate::server::{lock, Server};

/// How many tokens Codex lets a conversation have with the models of a ChatGPT plan.
pub const WINDOW_TOKENS: u32 = 258_400;
/// Conversations that one sign-in keeps for a later message.
const KEPT: usize = 8;

/// Which model answers, and how hard it thinks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexConfig {
    pub sign_in: SignIn,
    /// Empty for the model that Codex uses when nobody chose one.
    pub model: String,
    /// Empty for the level that the model uses when nobody chose one.
    pub effort: String,
}

/// A model of a ChatGPT plan, asked through Codex.
pub struct CodexModel {
    config: CodexConfig,
    servers: Arc<Servers>,
    current: Mutex<Option<(Arc<Server>, Conversation)>>,
}

impl CodexModel {
    pub fn new(config: CodexConfig) -> Self {
        Self::with_servers(config, Servers::installed())
    }

    pub fn with_servers(config: CodexConfig, servers: Arc<Servers>) -> Self {
        Self { config, servers, current: Mutex::default() }
    }

    fn ask(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let server = self.servers.get(&self.config.sign_in)?;
        let models = account::listed(&server)?;
        let known = models.iter().find(|m| if self.config.model.is_empty() { m.is_default } else { m.id == self.config.model });
        let model = known.map_or(self.config.model.as_str(), |known| known.id.as_str());
        let (system, messages) = items::split(messages);
        let setup = Setup { model: model.into(), system, tools: items::tools(tools) };
        let mut conversation = match self.earlier(&server, &setup, messages) {
            Some(conversation) => conversation,
            None => Conversation::start(&server, setup)?,
        };
        let heard = conversation
            .send(&server, messages, effort(known, &self.config.effort))
            .and_then(|()| conversation.hear(&server, cancel, on_text, on_thinking));
        match heard {
            Ok(reply) if reply.finish_reason != eva_harness::FinishReason::Cancelled => {
                *lock(&self.current) = Some((server, conversation));
                Ok(reply)
            }
            // Its model may have said more than Eva knows, so nothing goes on from here.
            other => {
                conversation.end(&server);
                other
            }
        }
    }

    /// The conversation that this request goes on with, when there is one.
    fn earlier(&self, server: &Arc<Server>, setup: &Setup, messages: &[Message]) -> Option<Conversation> {
        if let Some((its_server, conversation)) = lock(&self.current).take() {
            if Arc::ptr_eq(&its_server, server) && conversation.continues(setup, messages) {
                return Some(conversation);
            }
            put_aside(&its_server, conversation);
        }
        let mut idle = lock(&server.idle);
        let position = idle.iter().rposition(|conversation| conversation.continues(setup, messages))?;
        Some(idle.remove(position))
    }
}

/// A conversation whose last answer is complete can go on later. Any other one ends.
fn put_aside(server: &Server, conversation: Conversation) {
    if conversation.is_open() || server.has_ended() {
        return conversation.end(server);
    }
    let mut idle = lock(&server.idle);
    idle.push(conversation);
    if idle.len() > KEPT {
        idle.remove(0).end(server);
    }
}

impl Drop for CodexModel {
    fn drop(&mut self) {
        if let Some((server, conversation)) = lock(&self.current).take() {
            put_aside(&server, conversation);
        }
    }
}

/// The level for a request. It is always sent, because Codex would otherwise use the one from the
/// person's own Codex settings.
fn effort(model: Option<&ModelInfo>, wanted: &str) -> &'static str {
    let levels: Vec<&'static str> = eva_router::EFFORT_LEVELS
        .into_iter()
        .filter(|level| model.is_none_or(|model| model.efforts.iter().any(|known| known == level)))
        .collect();
    let usual = model.map_or("", |model| model.default_effort.as_str());
    [wanted, usual, "medium"]
        .into_iter()
        .map(|level| eva_router::clamp_effort(&levels, level))
        .find(|level| !level.is_empty())
        .unwrap_or("medium")
}

impl Model for CodexModel {
    fn complete(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        self.complete_stream(messages, tools, &AtomicBool::new(false), on_text, &mut |_| {})
    }

    fn complete_stream(
        &self,
        messages: &[Message],
        tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        match self.ask(messages, tools, cancel, on_text, on_thinking) {
            // Codex ended before the first word, such as after an update. A new one has the whole
            // conversation in this request.
            Err(HarnessError::ModelTransient { .. }) if self.servers.has_ended(&self.config.sign_in) => {
                self.ask(messages, tools, cancel, on_text, on_thinking)
            }
            Err(error) => {
                if failure::is_sign_in(&error) {
                    self.servers.end(&self.config.sign_in);
                }
                Err(error)
            }
            answer => answer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_the_model_does_not_have_becomes_the_nearest_one() {
        let model = ModelInfo {
            id: "demo".into(),
            label: "Demo".into(),
            efforts: ["low", "medium", "high", "ultra"].map(String::from).into(),
            default_effort: "medium".into(),
            images: true,
            is_default: true,
        };
        assert_eq!(effort(Some(&model), "max"), "high");
        assert_eq!(effort(Some(&model), ""), "medium");
        assert_eq!(effort(None, "xhigh"), "xhigh", "an unknown model gets what was asked for");
        assert_eq!(effort(None, "default"), "medium");
    }
}
