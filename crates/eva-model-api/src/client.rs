//! One client for both services: it sends the conversation, listens until the answer is complete,
//! and leaves out what a model does not take.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard};
use std::time::Duration;

use eva_harness::model::{
    note_retry_after, note_sent_back, wants_less_thinking, wants_max_output_tokens,
};
use eva_harness::line::StreamAgent;
use eva_harness::{
    first_word_wait, is_context_too_long, kept_by, stream_agent, stream_error, FinishReason, HarnessError, Message, Model,
    ModelReply, SentBack, Silence, ToolSpec,
};
use serde_json::value::RawValue;
use serde_json::Value;

use crate::answer::{Answer, Tell};
use crate::history::{History, Telling};
use crate::wire::{self, Item};
use crate::{anthropic, openai, tools, Service, Trouble};

/// The level for a request that needs little thinking, when nobody knows a lower one.
const LEAST: &str = "low";

pub struct ApiConfig {
    pub service: Service,
    /// The address of the service, or of a relay of Eva that holds the key.
    pub base_url: String,
    /// `base_url` is a relay. It gets the key of the relay, and adds what the service wants.
    pub relayed: bool,
    pub model: String,
    pub api_key: String,
    /// Gives the token for each request, in place of `api_key`: one that lives shorter than a turn.
    pub tokens: Option<Arc<dyn Tokens>>,
    /// How long the service may be silent.
    pub timeout: Duration,
    /// Tokens for the thinking and the answer together.
    pub max_tokens: Option<u32>,
    /// The effort level. Empty for the model's own.
    pub effort: String,
    /// The lowest level that this model takes, when it is known.
    pub least_effort: Option<String>,
    /// Whether the model decides by itself how long it thinks, as the service lists it.
    pub adaptive: Option<bool>,
    /// Shared by the clients of one turn.
    pub memory: Memory,
}

/// Where the token of a sign-in comes from.
pub trait Tokens: Send + Sync {
    /// One that is valid now. `refused` is one that the service did not take a moment ago.
    fn token(&self, refused: Option<&str>) -> Result<String, HarnessError>;
}

/// What the requests of one turn have shown. A client can live for one request only.
#[derive(Clone, Default)]
pub struct Memory(Arc<Turn>);

#[derive(Default)]
struct Turn {
    /// The tools of the last request that had some.
    tools: Mutex<Option<Arc<RawValue>>>,
    /// The service refused the thinking of this conversation.
    no_thinking_back: AtomicBool,
}

/// What a request asks for.
pub(crate) struct Ask<'a> {
    pub model: &'a str,
    pub max_tokens: Option<u32>,
    pub effort: Option<&'a str>,
    /// The model may think as long as it needs (Anthropic).
    pub thinks: bool,
    /// A summary of the thinking for the person (OpenAI).
    pub summary: bool,
    pub tools: Option<&'a RawValue>,
    /// The tools stand there because the conversation holds calls, but none may be called now.
    pub only_text: bool,
    /// A ChatGPT plan answers, which takes less than OpenAI does for a key.
    pub plan: bool,
}

/// The parts of a request that a model can refuse.
#[derive(Clone, Copy, PartialEq)]
struct Form {
    effort: bool,
    thinks: bool,
    summary: bool,
    /// The answer may be as long as somebody set it.
    long: bool,
    /// With the thinking of earlier replies.
    thinking_back: bool,
}

/// What a model did not take, until the program ends.
#[derive(Clone, Default)]
struct Refused {
    effort: Option<String>,
    thinks: bool,
    summary: bool,
    long: bool,
}

/// The service, its address and the model.
type Asked = (&'static str, String, String);

static REFUSED: Mutex<BTreeMap<Asked, Refused>> = Mutex::new(BTreeMap::new());

fn refused() -> MutexGuard<'static, BTreeMap<Asked, Refused>> {
    REFUSED.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct ApiClient {
    config: ApiConfig,
    url: String,
    agent: StreamAgent,
    /// How long the service may send nothing. Both can think for minutes, also between two parts of
    /// an answer, and show nothing of it.
    wait: Duration,
    /// Called for every piece of a tool call, which has no event of its own.
    pub on_tool_piece: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl ApiClient {
    pub fn new(config: ApiConfig) -> Self {
        let base = config.base_url.trim().trim_end_matches('/');
        let url = format!("{base}{}", config.service.path());
        let address = match config.service {
            Service::Anthropic => "https://api.anthropic.com/v1",
            Service::OpenAi | Service::ChatGptPlan => "https://api.openai.com/v1",
        };
        let wait = first_word_wait(address, config.timeout);
        Self { config, url, agent: stream_agent(wait), wait, on_tool_piece: None }
    }

    fn place(&self) -> Asked {
        (self.config.service.name(), self.config.base_url.clone(), self.config.model.clone())
    }

    /// The level for this request. A lower one than usual when the model should think less.
    fn effort(&self) -> Option<&str> {
        let least = self.config.least_effort.as_deref();
        let usual = Some(self.config.effort.as_str()).filter(|level| !level.is_empty());
        if wants_less_thinking() { least.or(usual.map(|_| LEAST)) } else { usual }
    }

    fn max_tokens(&self) -> Option<u32> {
        match (self.config.max_tokens, wants_max_output_tokens()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    fn first_form(&self, messages: &[Message]) -> Form {
        let known = refused().get(&self.place()).cloned().unwrap_or_default();
        let claude = self.config.service == Service::Anthropic;
        let name = self.config.service.name();
        let holds_thinking = |m: &Message| matches!(m, Message::Assistant { provider_data, .. } if kept_by(provider_data.as_deref(), name).is_some());
        Form {
            effort: self.effort().is_some() && known.effort.as_deref() != self.effort(),
            thinks: claude && self.config.adaptive != Some(false) && !known.thinks,
            summary: !claude && !known.summary,
            long: self.max_tokens().is_some() && !known.long && self.config.service != Service::ChatGptPlan,
            thinking_back: messages.iter().any(holds_thinking) && !self.config.memory.0.no_thinking_back.load(Ordering::Relaxed),
        }
    }

    /// What the request leaves out after this refusal. `None` when nothing would help.
    fn without(&self, form: Form, error: &HarnessError) -> Option<Form> {
        let HarnessError::ModelHttp { status, body } = error else { return None };
        if *status != 413 && is_context_too_long(error) {
            return None;
        }
        let trouble = Trouble::of(self.config.service, *status, body)?;
        match trouble {
            // The turn itself goes on without the file, or not at all.
            Trouble::Account(_) | Trouble::Pictures | Trouble::Pdfs | Trouble::Large => None,
            Trouble::Effort if form.effort => Some(Form { effort: false, ..form }),
            Trouble::Length if form.long => Some(Form { long: false, ..form }),
            Trouble::Summary if form.summary => Some(Form { summary: false, ..form }),
            Trouble::Thinking if form.thinks => Some(Form { thinks: false, ..form }),
            // A model of OpenAI that does not think refuses the whole field.
            Trouble::Thinking if form.summary => Some(Form { summary: false, effort: false, ..form }),
            // The last thing that can be wrong with a conversation that worked before.
            _ if form.thinking_back => Some(Form { thinking_back: false, ..form }),
            _ => None,
        }
    }

    /// Remember what had to be left out, now that the request worked without it.
    fn learn(&self, first: Form, last: Form) {
        if first == last {
            return;
        }
        if first.thinking_back && !last.thinking_back {
            self.config.memory.0.no_thinking_back.store(true, Ordering::Relaxed);
        }
        let mut all = refused();
        let known = all.entry(self.place()).or_default();
        if first.effort && !last.effort {
            known.effort = self.effort().map(str::to_string);
        }
        known.thinks |= first.thinks && !last.thinks;
        known.summary |= first.summary && !last.summary;
        known.long |= first.long && !last.long;
    }

    fn body(&self, messages: &[Message], specs: &[ToolSpec], form: Form) -> Vec<u8> {
        let service = self.config.service;
        let listed = {
            let mut last = self.config.memory.0.tools.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(new) = tools::listed(service, specs) {
                *last = Some(new.into());
            }
            last.clone()
        };
        let calls = messages.iter().any(|m| matches!(m, Message::Assistant { tool_calls, .. } if !tool_calls.is_empty()));
        // A request without tools still names the ones that the conversation holds calls of. The
        // service then reads the beginning from its cache, and the thinking keeps its place.
        let listed = listed.filter(|_| calls || !specs.is_empty());
        let telling = Telling { service: service.name(), thinking: form.thinking_back, calls_as_text: calls && listed.is_none() };
        let history = History::of(messages, telling);
        let ask = Ask {
            model: &self.config.model,
            // Without a number the model writes as much as it can.
            max_tokens: self.max_tokens().filter(|_| form.long),
            effort: self.effort().filter(|_| form.effort),
            thinks: form.thinks,
            summary: form.summary,
            tools: listed.as_deref(),
            only_text: specs.is_empty(),
            plan: service == Service::ChatGptPlan,
        };
        match service {
            Service::Anthropic => anthropic::body(&ask, &history),
            Service::OpenAi | Service::ChatGptPlan => openai::body(&ask, &history),
        }
    }

    fn ask(&self, messages: &[Message], specs: &[ToolSpec], cancel: &AtomicBool, tell: &mut Tell) -> Result<ModelReply, HarnessError> {
        let first = self.first_form(messages);
        let mut form = first;
        loop {
            note_sent_back(SentBack { kept: form.thinking_back, ..SentBack::default() });
            match self.once(self.body(messages, specs, form), form, cancel, tell) {
                Err(error) => match self.without(form, &error) {
                    Some(less) => form = less,
                    None => return Err(self.told(error)),
                },
                Ok(reply) => {
                    self.learn(first, form);
                    return Ok(reply);
                }
            }
        }
    }

    /// An account that cannot pay is not asked again, and the person reads what to do about it. A
    /// request with too many bytes says nothing about the window of the model.
    fn told(&self, error: HarnessError) -> HarnessError {
        match &error {
            HarnessError::ModelHttp { status, body } => match Trouble::of(self.config.service, *status, body) {
                Some(Trouble::Account(sentence)) => HarnessError::ModelAccount(sentence.into()),
                Some(Trouble::Large) => HarnessError::Model(Trouble::Large.sentence().into()),
                _ => error,
            },
            _ => error,
        }
    }

    fn headers(&self, key: &str, form: Form) -> Vec<(&'static str, String)> {
        if self.config.relayed {
            return vec![("Authorization", format!("Bearer {key}"))];
        }
        self.config.service.headers(key, form.thinks)
    }

    fn once(&self, body: Vec<u8>, form: Form, cancel: &AtomicBool, tell: &mut Tell) -> Result<ModelReply, HarnessError> {
        let Some(tokens) = &self.config.tokens else { return self.sent(&self.config.api_key, body, form, cancel, tell) };
        let token = tokens.token(None)?;
        match self.sent(&token, body.clone(), form, cancel, tell) {
            // The service says this in place of an answer, so nothing of it was shown.
            Err(HarnessError::ModelHttp { status: 401, .. }) => self.sent(&tokens.token(Some(&token))?, body, form, cancel, tell),
            answer => answer,
        }
    }

    fn sent(&self, key: &str, body: Vec<u8>, form: Form, cancel: &AtomicBool, tell: &mut Tell) -> Result<ModelReply, HarnessError> {
        let mut answer: Box<dyn Answer> = match self.config.service {
            Service::Anthropic => Box::<anthropic::Reader>::default(),
            service => Box::new(openai::Reader::new(service)),
        };
        let request = wire::Request { agent: self.agent.clone(), url: self.url.clone(), headers: self.headers(key, form), body };
        // Dropped on every way out of here, which stops the thread.
        let (items, _listening) = wire::begin(request);
        let mut silence = Silence::new(self.wait, self.wait);
        loop {
            let item = items.recv_timeout(Duration::from_millis(50));
            if cancel.load(Ordering::Relaxed) {
                return Ok(answer.heard().cancelled());
            }
            match item {
                Ok(Item::Alive) => silence.sign(),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Ok(Item::Event(data)) => {
                    let event: Value = serde_json::from_str(&data).map_err(|e| match e.is_eof() {
                        // The connection broke in the middle of it.
                        true => ended(answer.heard().any),
                        false => HarnessError::Model(format!("invalid JSON in model stream chunk: {e}")),
                    })?;
                    if answer.take(&event, tell)? {
                        return answer.finish(tell);
                    }
                    match tell.stage.take() {
                        Some(stage) => silence.word(stage),
                        None => silence.sign(),
                    }
                }
                Ok(Item::Refused { status, wait, body }) => {
                    wait.into_iter().for_each(note_retry_after);
                    return Err(HarnessError::ModelHttp { status, body });
                }
                Ok(Item::Unreached(error)) => return Err(error),
                Ok(Item::Ended(Some(error))) => return Err(stream_error(&error, answer.heard().any)),
                Ok(Item::Ended(None)) | Err(mpsc::RecvTimeoutError::Disconnected) => return Err(ended(answer.heard().any)),
            }
            if let Err(end) = silence.check(tell.thinking) {
                return Err(silent(&end, answer.heard().any));
            }
        }
    }
}

/// The service said nothing for too long.
fn silent(end: &str, any: bool) -> HarnessError {
    let message = format!("the model server {end}");
    if any { HarnessError::ModelCut(message) } else { HarnessError::ModelTransient { message } }
}

/// Both services say when an answer is complete, so one that only ends is not.
fn ended(any: bool) -> HarnessError {
    if any {
        HarnessError::ModelCut("The model stream ended before the reply was complete.".into())
    } else {
        HarnessError::ModelTransient { message: "The model server closed the connection before it answered.".into() }
    }
}

impl Model for ApiClient {
    fn complete(&self, messages: &[Message], tools: &[ToolSpec], on_text: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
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
        if cancel.load(Ordering::Relaxed) {
            return Ok(ModelReply {
                content: String::new(),
                reasoning: None,
                tool_calls: Vec::new(),
                finish_reason: FinishReason::Cancelled,
                usage: None,
                provider_data: None,
            });
        }
        let piece = || self.on_tool_piece.iter().for_each(|tell| tell());
        self.ask(messages, tools, cancel, &mut Tell { text: on_text, thinking: on_thinking, call: &piece, stage: None })
    }
}
