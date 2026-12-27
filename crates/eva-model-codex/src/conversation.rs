//! One conversation that Codex keeps for Eva, and one answer of its model.
//!
//! While the model waits for the results of its tool calls, its answer stays open: Eva gives the
//! results to the same answer, and the model goes on with everything it already read and thought.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use eva_harness::{FinishReason, HarnessError, Message, ModelReply, ToolCall, Usage};
use serde_json::{json, Value};

use crate::server::{Event, Server};
use crate::{failure, isolation, items};

const LOOK: Duration = Duration::from_millis(50);
/// Codex gives up on a silent model by itself before this.
const SILENCE: Duration = Duration::from_secs(900);
/// How long a call waits for the end of the answer around it.
const LATE_END: Duration = Duration::from_secs(3);
/// Eva already limits how long a result is. Without this Codex would cut out the middle once more.
const RESULT_TOKENS: u32 = 1_000_000;

/// The folder that Codex stands in: one that has no project files, and that nobody can put some in.
pub(crate) fn folder() -> &'static Path {
    Path::new(if cfg!(windows) { "C:\\" } else { "/" })
}

/// What a conversation keeps from its start to its end.
#[derive(Clone, PartialEq)]
pub(crate) struct Setup {
    pub(crate) model: String,
    pub(crate) system: String,
    pub(crate) tools: Vec<Value>,
}

impl Setup {
    fn tool_names(&self) -> Vec<String> {
        self.tools.iter().filter_map(|tool| Some(tool["name"].as_str()?.to_string())).collect()
    }
}

pub(crate) struct Conversation {
    id: String,
    events: Receiver<Event>,
    setup: Setup,
    tool_names: Vec<String>,
    /// What the model has, as Eva said and heard it.
    said: Vec<Message>,
    /// The answer that waits for the results of its calls.
    open: Option<Open>,
}

#[derive(Default)]
struct Open {
    turn: String,
    calls: Vec<String>,
    /// Codex's own request for the result of each call. It can come after the call itself.
    asks: HashMap<String, Value>,
    results: HashMap<String, Value>,
}

impl Open {
    fn give(&mut self, server: &Server) {
        let ready: Vec<String> = self.results.keys().filter(|id| self.asks.contains_key(*id)).cloned().collect();
        for id in ready {
            if let (Some(ask), Some(result)) = (self.asks.remove(&id), self.results.remove(&id)) {
                server.answer(&ask, result);
            }
        }
    }
}

impl Conversation {
    /// Begins a conversation that has Eva's tools only. The model is not asked anything yet.
    pub(crate) fn start(server: &Server, setup: Setup) -> Result<Self, HarnessError> {
        let params = json!({
            "cwd": folder(),
            "model": setup.model,
            "baseInstructions": setup.system,
            "developerInstructions": "",
            "dynamicTools": setup.tools,
            "isolatedDynamicTools": true,
            "environments": [],
            "ephemeral": true,
            "experimentalRawEvents": true,
            // Nothing should ever ask. When something does, Eva declines it.
            "approvalPolicy": "untrusted",
            "sandbox": "read-only",
            "config": {"tool_output_token_limit": RESULT_TOKENS, "web_search": "disabled"},
        });
        let started = server.call("thread/start", params).map_err(failure::of_request)?;
        let Some(id) = started["thread"]["id"].as_str().map(str::to_string) else {
            return Err(HarnessError::Model("Codex started a conversation without a name.".into()));
        };
        if let Err(why) = isolation::check(server, &id, &started) {
            server.forget(&id);
            return Err(why);
        }
        let events = server.listen(&id);
        Ok(Self { id, events, tool_names: setup.tool_names(), setup, said: Vec::new(), open: None })
    }

    /// Whether the model has everything of `messages` but the last ones, so that only those are new.
    pub(crate) fn continues(&self, setup: &Setup, messages: &[Message]) -> bool {
        if self.setup != *setup || messages.len() <= self.said.len() {
            return false;
        }
        let (old, new) = messages.split_at(self.said.len());
        if !self.said.iter().zip(old).all(|(said, message)| items::same(said, message)) {
            return false;
        }
        match &self.open {
            None => matches!(new[0], Message::User { .. } | Message::System { .. }),
            Some(open) => {
                let results: HashSet<&str> = results(new).iter().filter_map(|message| result_id(message)).collect();
                open.calls.len() == results.len() && open.calls.iter().all(|id| results.contains(id.as_str()))
            }
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Lets go of the conversation. An answer that still waits for something ends.
    pub(crate) fn end(self, server: &Server) {
        if let Some(open) = &self.open {
            server.interrupt(&self.id, &open.turn);
        }
        server.forget(&self.id);
    }

    /// Gives the model the part of `messages` that it does not have, and lets it answer.
    pub(crate) fn send(&mut self, server: &Server, messages: &[Message], effort: &str) -> Result<(), HarnessError> {
        let new = &messages[self.said.len()..];
        if let Some(open) = &mut self.open {
            let results = results(new);
            // What the person added comes first: the model goes on as soon as it has the results.
            say(server, &self.id, &new[results.len()..])?;
            for message in results {
                let Message::Tool { tool_call_id, content, is_error, images, .. } = message else { continue };
                let result = json!({"success": !is_error, "contentItems": items::result(content, images)});
                open.results.insert(tool_call_id.clone(), result);
            }
            open.calls.clear();
            open.give(server);
        } else {
            while self.events.try_recv().is_ok() {}
            say(server, &self.id, new)?;
            let ask = json!({"threadId": self.id, "input": [], "effort": effort, "summary": "auto"});
            let started = server.call("turn/start", ask).map_err(failure::of_request)?;
            let turn = started["turn"]["id"].as_str().unwrap_or_default().to_string();
            self.open = Some(Open { turn, ..Open::default() });
        }
        self.said.extend_from_slice(new);
        Ok(())
    }

    /// Reads the answer up to its end or its next tool calls.
    pub(crate) fn hear(
        &mut self,
        server: &Server,
        cancel: &AtomicBool,
        on_text: &mut dyn FnMut(&str),
        on_thinking: &mut dyn FnMut(&str),
    ) -> Result<ModelReply, HarnessError> {
        let mut heard = Heard {
            old: self.said.iter().flat_map(call_ids).map(str::to_string).collect(),
            content: String::new(),
            thinking: String::new(),
            calls: Vec::new(),
            usage: None,
            part: String::new(),
            on_text,
            on_thinking,
        };
        let mut last = Instant::now();
        let finish = loop {
            if cancel.load(Ordering::Relaxed) {
                break FinishReason::Cancelled;
            }
            let event = match self.events.recv_timeout(LOOK) {
                Ok(event) => event,
                Err(RecvTimeoutError::Disconnected) => return Err(failure::gone(heard.begun())),
                Err(RecvTimeoutError::Timeout) => {
                    let asked = self.open.as_ref().is_some_and(|open| !open.asks.is_empty());
                    if asked && !heard.calls.is_empty() && last.elapsed() > LATE_END {
                        break FinishReason::ToolCalls;
                    }
                    if last.elapsed() > SILENCE {
                        return Err(failure::gone(heard.begun()));
                    }
                    continue;
                }
            };
            last = Instant::now();
            match event {
                Event::Asks { id, method, params } => self.asked(server, id, &method, &params, &mut heard)?,
                Event::Says { method, params } => {
                    if let Some(what) = isolation::foreign(&method, &params, &self.tool_names) {
                        return Err(isolation::stopped(what));
                    }
                    match method.as_str() {
                        "rawResponse/completed" => {
                            heard.usage = usage(&params["usage"]).or(heard.usage);
                            if !heard.calls.is_empty() {
                                break FinishReason::ToolCalls;
                            }
                        }
                        "thread/tokenUsage/updated" => {
                            heard.usage = thread_usage(&params).or(heard.usage);
                        }
                        "turn/completed" => {
                            self.open = None;
                            match params["turn"]["status"].as_str() {
                                Some("completed") => break FinishReason::Stop,
                                Some("failed") => {
                                    return Err(failure::of_answer(server, &params["turn"]["error"], heard.begun()))
                                }
                                _ => return Err(failure::gone(heard.begun())),
                            }
                        }
                        _ => heard.take(&method, &params, &self.tool_names),
                    }
                }
            }
        };
        let reply = heard.reply(finish);
        if let Some(open) = &mut self.open {
            open.calls = reply.tool_calls.iter().map(|call| call.id.clone()).collect();
        }
        self.said.push(Message::Assistant {
            content: reply.content.as_str().into(),
            reasoning: None,
            tool_calls: reply.tool_calls.clone(),
            provider_data: None,
        });
        Ok(reply)
    }

    /// Codex waits for something: the result of one of Eva's tools, and never anything else.
    fn asked(
        &mut self,
        server: &Server,
        ask: Value,
        method: &str,
        params: &Value,
        heard: &mut Heard<'_>,
    ) -> Result<(), HarnessError> {
        let name = params["tool"].as_str().unwrap_or_default();
        if method != "item/tool/call" || !self.tool_names.iter().any(|own| own == name) {
            server.refuse(&ask);
            return Err(isolation::stopped(if method == "item/tool/call" { name } else { method }));
        }
        let call = params["callId"].as_str().unwrap_or_default().to_string();
        let open = self.open.get_or_insert_with(Open::default);
        open.asks.insert(call.clone(), ask);
        if open.results.contains_key(&call) {
            open.give(server);
        } else {
            heard.call(&call, name, params["arguments"].to_string());
        }
        Ok(())
    }
}

fn say(server: &Server, conversation: &str, messages: &[Message]) -> Result<(), HarnessError> {
    if messages.is_empty() {
        return Ok(());
    }
    let items = json!({"threadId": conversation, "items": items::history(messages)});
    server.call("thread/inject_items", items).map(drop).map_err(failure::of_request)
}

/// The results at the start of `messages`.
fn results(messages: &[Message]) -> &[Message] {
    let count = messages.iter().take_while(|message| result_id(message).is_some()).count();
    &messages[..count]
}

fn result_id(message: &Message) -> Option<&str> {
    match message {
        Message::Tool { tool_call_id, .. } => Some(tool_call_id),
        _ => None,
    }
}

fn call_ids(message: &Message) -> impl Iterator<Item = &str> {
    let calls = match message {
        Message::Assistant { tool_calls, .. } => tool_calls.as_slice(),
        _ => &[],
    };
    calls.iter().map(|call| call.id.as_str())
}

fn usage(usage: &Value) -> Option<Usage> {
    let count = |camel: &str, snake: &str| usage[camel].as_u64().or_else(|| usage[snake].as_u64());
    let prompt_tokens = count("inputTokens", "input_tokens")?;
    let completion_tokens = count("outputTokens", "output_tokens")?;
    let total_tokens = count("totalTokens", "total_tokens").unwrap_or(prompt_tokens + completion_tokens);
    let cached_tokens = count("cachedInputTokens", "cached_input_tokens").unwrap_or_default();
    Some(Usage { prompt_tokens, completion_tokens, total_tokens, cached_tokens })
}

/// Token counts reported by Codex app-server's `thread/tokenUsage/updated` notification.
pub(crate) fn thread_usage(params: &Value) -> Option<Usage> {
    let token_usage = params.get("tokenUsage").or_else(|| params.get("token_usage")).unwrap_or(params);
    usage(&token_usage["last"])
        .or_else(|| usage(&token_usage["total"]))
        .or_else(|| usage(token_usage))
}

/// The answer as far as it came.
struct Heard<'a> {
    /// The calls of earlier answers. Codex tells of them again when Eva hands over a conversation.
    old: HashSet<String>,
    content: String,
    thinking: String,
    calls: Vec<ToolCall>,
    usage: Option<Usage>,
    /// The part of the answer that the last text belongs to. Codex can send several.
    part: String,
    on_text: &'a mut dyn FnMut(&str),
    on_thinking: &'a mut dyn FnMut(&str),
}

impl Heard<'_> {
    fn begun(&self) -> bool {
        !self.content.is_empty() || !self.thinking.is_empty()
    }

    fn take(&mut self, method: &str, params: &Value, tools: &[String]) {
        let item = &params["item"];
        match method {
            "item/agentMessage/delta" => {
                self.text(params["itemId"].as_str().unwrap_or_default(), params["delta"].as_str().unwrap_or_default());
            }
            // Its text came in pieces before, unless Codex sent it in one.
            "item/completed" if item["type"] == "agentMessage" => {
                let part = item["id"].as_str().unwrap_or_default();
                if self.part != part {
                    self.text(part, item["text"].as_str().unwrap_or_default());
                }
            }
            "item/reasoning/summaryTextDelta" => self.think(params["delta"].as_str().unwrap_or_default()),
            "item/reasoning/summaryPartAdded" if !self.thinking.is_empty() => self.think("\n\n"),
            "rawResponseItem/completed" if item["type"] == "function_call" => {
                let name = item["name"].as_str().unwrap_or_default();
                // Codex itself tells the model that a tool does not exist.
                if tools.iter().any(|own| own == name) {
                    let arguments = item["arguments"].as_str().unwrap_or_default().to_string();
                    self.call(item["call_id"].as_str().unwrap_or_default(), name, arguments);
                }
            }
            _ => {}
        }
    }

    fn text(&mut self, part: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.part != part {
            self.part = part.to_string();
            if !self.content.is_empty() {
                self.content.push_str("\n\n");
                (self.on_text)("\n\n");
            }
        }
        self.content.push_str(text);
        (self.on_text)(text);
    }

    fn think(&mut self, text: &str) {
        self.thinking.push_str(text);
        (self.on_thinking)(text);
    }

    /// Codex tells of a call twice: as the model wrote it, and as a request for its result.
    fn call(&mut self, id: &str, name: &str, arguments: String) {
        if !self.old.contains(id) && !self.calls.iter().any(|call| call.id == id) {
            self.calls.push(ToolCall { id: id.into(), name: name.into(), arguments, provider_data: None });
        }
    }

    fn reply(self, finish_reason: FinishReason) -> ModelReply {
        ModelReply {
            content: self.content,
            reasoning: (!self.thinking.is_empty()).then_some(self.thinking),
            tool_calls: if finish_reason == FinishReason::Cancelled { Vec::new() } else { self.calls },
            finish_reason,
            usage: self.usage,
            provider_data: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_token_usage_updated_reads_last_and_snake_case_counts() {
        let camel = json!({
            "threadId": "t1",
            "tokenUsage": {
                "last": {
                    "inputTokens": 24_000,
                    "cachedInputTokens": 18_000,
                    "outputTokens": 1_200,
                    "totalTokens": 25_200
                },
                "total": {
                    "inputTokens": 90_000,
                    "cachedInputTokens": 60_000,
                    "outputTokens": 4_000,
                    "totalTokens": 94_000
                }
            }
        });
        assert_eq!(
            thread_usage(&camel),
            Some(Usage { prompt_tokens: 24_000, completion_tokens: 1_200, total_tokens: 25_200, cached_tokens: 18_000 })
        );

        let snake = json!({
            "token_usage": {
                "total": {
                    "input_tokens": 5_000,
                    "cached_input_tokens": 1_000,
                    "output_tokens": 400
                }
            }
        });
        assert_eq!(
            thread_usage(&snake),
            Some(Usage { prompt_tokens: 5_000, completion_tokens: 400, total_tokens: 5_400, cached_tokens: 1_000 })
        );
    }
}
