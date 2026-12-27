//! Scripted model implementation for deterministic offline tests.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eva_harness::{FinishReason, HarnessError, Message, Model, ModelReply, ToolCall, ToolSpec, Usage};

/// One canned reply returned by [`ScriptedModel`].
#[derive(Debug, Clone)]
pub struct ScriptedStep {
    pub content: String,
    pub reasoning: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub finish_reason: FinishReason,
    pub usage: Option<Usage>,
    pub delay: Option<Duration>,
}

impl ScriptedStep {
    /// A final assistant reply with no tool calls.
    pub fn reply(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            reasoning: None,
            tool_calls: Vec::new(),
            finish_reason: FinishReason::Stop,
            usage: None,
            delay: None,
        }
    }

    /// A step that requests a single tool call.
    pub fn tool_call(
        id: impl Into<String>,
        name: impl Into<String>,
        arguments: impl Into<String>,
    ) -> Self {
        Self {
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ToolCall {
                id: id.into(),
                name: name.into(),
                arguments: arguments.into(),
                provider_data: None,
            }],
            finish_reason: FinishReason::ToolCalls,
            usage: None,
            delay: None,
        }
    }

    /// A step that requests multiple tool calls at once.
    pub fn tool_calls(calls: Vec<ToolCall>) -> Self {
        Self {
            content: String::new(),
            reasoning: None,
            tool_calls: calls,
            finish_reason: FinishReason::ToolCalls,
            usage: None,
            delay: None,
        }
    }

    /// Attach explicit token usage to this step.
    pub fn with_usage(mut self, prompt_tokens: u64, completion_tokens: u64) -> Self {
        self.usage = Some(Usage {
            prompt_tokens,
            completion_tokens,
            total_tokens: prompt_tokens + completion_tokens,
            ..Default::default()
        });
        self
    }

    /// Sleep for `delay` before returning (interruptible by `cancel`).
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }
}

/// Deterministic [`Model`] that replays a queue of [`ScriptedStep`]s.
pub struct ScriptedModel {
    steps: Mutex<VecDeque<ScriptedStep>>,
    fallback: Option<ScriptedStep>,
}

impl ScriptedModel {
    /// Create a model that returns `steps` in order.
    pub fn from_steps(steps: impl Into<Vec<ScriptedStep>>) -> Self {
        Self {
            steps: Mutex::new(VecDeque::from(steps.into())),
            fallback: None,
        }
    }

    /// Repeat `step` whenever the scripted queue runs out (useful for testing limits).
    pub fn with_fallback(mut self, step: ScriptedStep) -> Self {
        self.fallback = Some(step);
        self
    }

    fn next_step(&self) -> Result<ScriptedStep, HarnessError> {
        let mut guard = self
            .steps
            .lock()
            .map_err(|_| HarnessError::Model("scripted model lock poisoned".to_string()))?;
        if let Some(step) = guard.pop_front() {
            return Ok(step);
        }
        if let Some(ref fb) = self.fallback {
            return Ok(fb.clone());
        }
        Err(HarnessError::Model(
            "scripted model ran out of steps".to_string(),
        ))
    }
}

impl Model for ScriptedModel {
    fn complete(
        &self,
        _messages: &[Message],
        _tools: &[ToolSpec],
        on_text: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let step = self.next_step()?;
        if !step.content.is_empty() {
            on_text(&step.content);
        }
        Ok(ModelReply {
            content: step.content,
            reasoning: step.reasoning,
            tool_calls: step.tool_calls,
            finish_reason: step.finish_reason,
            usage: step.usage,
            provider_data: None,
        })
    }

    fn complete_stream(
        &self,
        _messages: &[Message],
        _tools: &[ToolSpec],
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(cancelled_reply());
        }
        let step = self.next_step()?;
        if let Some(delay) = step.delay {
            let start = Instant::now();
            while start.elapsed() < delay {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(cancelled_reply());
                }
                let remaining = delay.saturating_sub(start.elapsed());
                std::thread::sleep(remaining.min(Duration::from_millis(10)));
            }
        }
        if cancel.load(Ordering::Relaxed) {
            return Ok(cancelled_reply());
        }
        if let Some(ref reasoning) = step.reasoning {
            if !reasoning.is_empty() {
                on_thinking(reasoning);
            }
        }
        if !step.content.is_empty() {
            on_text(&step.content);
        }
        Ok(ModelReply {
            content: step.content,
            reasoning: step.reasoning,
            tool_calls: step.tool_calls,
            finish_reason: step.finish_reason,
            usage: step.usage,
            provider_data: None,
        })
    }
}

fn cancelled_reply() -> ModelReply {
    ModelReply {
        content: String::new(),
        reasoning: None,
        tool_calls: Vec::new(),
        finish_reason: FinishReason::Cancelled,
        usage: None,
        provider_data: None,
    }
}
