//! The conversation itself. Its state is what was asked and what came back, never a clock or a pipe.
use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::{Form, Permission};

/// The error code with which an agent says that nobody is signed in.
const SIGN_IN: i64 = -32000;
/// The answer to a request that Eva never offered to serve.
const NO_SUCH_METHOD: i64 = -32601;

/// How a conversation is opened.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rules {
    /// The conversation to go on with.
    pub resume: Option<String>,
    /// Ask for the old conversation although the agent did not say that it can load one.
    pub load_unasked: bool,
    /// Start a new conversation when the old one is gone.
    pub or_new: bool,
    /// The model that has to answer. Another one is a failure, never a silent change.
    pub model: Option<String>,
    /// Optional thinking/effort level config option (`category: "thought_level"`).
    pub thought_level: Option<String>,
    pub modes: Modes,
}

/// Which way of working the conversation has to be in. An agent names its ways itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    /// One of these has to count before the first message. The first that the agent has is taken.
    pub wanted: &'static [&'static str],
    /// Stop when none of them can be set. Otherwise an agent that names no ways is fine.
    pub must: bool,
    /// In these the agent works without its questions.
    pub unasked: &'static [&'static str],
}

/// Something to choose from: a model or a way of working.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offer {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hello {
    pub name: String,
    pub version: String,
    pub loads: bool,
    pub resumes: bool,
    pub signs_out: bool,
    pub closes: bool,
    pub prompt_images: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Opened {
    pub session: String,
    /// The old conversation could not be opened, and this is a new one.
    pub lost: bool,
    pub models: Vec<Offer>,
    /// The model that answers now, when the agent says it.
    pub model: Option<String>,
    pub mode: Option<String>,
    /// Thinking/effort levels offered via `configOptions` (`category: "thought_level"`).
    pub thought_levels: Vec<Offer>,
    pub thought_level: Option<String>,
}

/// One step of the agent, with everything it said about it so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    /// The values the agent gave it. Agents choose the names themselves.
    pub input: Value,
    pub output: Value,
    pub content: Value,
    pub locations: Vec<String>,
}

impl Call {
    fn take(&mut self, said: &Value) {
        let text = |name: &str| said[name].as_str().map(str::to_string);
        if let Some(name) = text("name").filter(|name| !name.trim().is_empty()) { self.name = name; }
        if let Some(title) = text("title").filter(|title| !title.trim().is_empty()) { self.title = title; }
        if let Some(kind) = text("kind") { self.kind = kind; }
        if let Some(status) = text("status") { self.status = status; }
        if let Some(value) = said.get("rawInput").filter(|v| !v.is_null()).or_else(|| said.get("args").filter(|v| !v.is_null())) {
            self.input = value.clone();
        }
        for (slot, name) in [(&mut self.output, "rawOutput"), (&mut self.content, "content")] {
            if let Some(value) = said.get(name).filter(|value| !value.is_null()) { *slot = value.clone(); }
        }
        if let Some(all) = said["locations"].as_array() {
            self.locations = all.iter().filter_map(|place| place["path"].as_str()).map(str::to_string).collect();
        }
    }

    pub fn is_over(&self) -> bool { matches!(self.status.as_str(), "completed" | "failed" | "error") }
    pub fn failed(&self) -> bool { matches!(self.status.as_str(), "failed" | "error") }
}

/// What the agent says about the size and the price of the conversation. Both are totals.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub used: u64,
    pub size: u64,
    pub cost: Option<(f64, String)>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_read_tokens: u64,
    pub cached_write_tokens: u64,
}

/// Why something did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Nobody is signed in to the agent.
    SignIn(String),
    /// The agent said no, in its own words.
    Said(String),
    /// The chosen model is not there, or the agent did not take it.
    Model(String),
    /// The agent would work without its questions, and that could not be changed.
    Unasked(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The agent answered. Now [`Talk::open`] can follow.
    Hello(Hello),
    /// The conversation is there, with the model and the way of working that were asked for.
    Opened(Opened),
    NotOpened(Failure),
    Text(String),
    Thought(String),
    Started(Call),
    Changed(Call),
    Finished(Call),
    /// The list of what the agent wants to do: the words and `pending`, `in_progress` or `completed`.
    Plan(Vec<(String, String)>),
    Asks(Permission),
    Form(Form),
    /// The agent does not wait for this answer any more.
    Withdrawn(String),
    Usage(Usage),
    /// The turn is over. The reason is the agent's own word for it.
    Ended(String),
    NotEnded(Failure),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Wait {
    Hello,
    Load,
    New,
    Model(String),
    Mode(String),
    ThoughtLevel(String),
    Prompt,
}

#[derive(Clone, Debug)]
enum Open {
    Permission { yes: Option<String>, no: Option<String> },
    Form,
}

pub struct Talk {
    folder: String,
    servers: Vec<Value>,
    next: i64,
    waits: BTreeMap<i64, Wait>,
    /// Requests of the agent that have no answer yet, by the text of their id.
    open: BTreeMap<String, (Value, Open)>,
    calls: BTreeMap<String, Call>,
    out: Vec<Value>,
    rules: Rules,
    hello: Hello,
    opened: Opened,
    /// Where the agent keeps its models and ways: in options, or in the older lists.
    options: Vec<Value>,
    old_models: Value,
    old_modes: Value,
    ready: bool,
    stopping: bool,
}

impl Talk {
    /// Say hello. `forms` tells the agent that it may ask questions with fields.
    pub fn new(folder: &str, version: &str, forms: bool) -> Self {
        let mut talk = Self {
            folder: folder.into(), servers: Vec::new(), next: 1, waits: BTreeMap::new(), open: BTreeMap::new(),
            calls: BTreeMap::new(), out: Vec::new(), rules: Rules::default(), hello: Hello::default(),
            opened: Opened::default(), options: Vec::new(), old_models: Value::Null, old_modes: Value::Null,
            ready: false, stopping: false,
        };
        // Files and terminals stay with the agent: Eva sees what it asks about, and serves nothing.
        let offers = if forms { json!({"elicitation": {"form": {}}}) } else { json!({}) };
        talk.ask("initialize", json!({
            "protocolVersion": 1,
            "clientInfo": {"name": "eva-d", "version": version},
            "clientCapabilities": offers,
        }), Wait::Hello);
        talk
    }

    /// Tool servers to hand to the agent with the conversation.
    pub fn with_servers(mut self, servers: &[Value]) -> Self {
        self.servers = servers.to_vec();
        self
    }

    /// The messages to send, in their order.
    pub fn take_out(&mut self) -> Vec<Value> { std::mem::take(&mut self.out) }

    pub fn session(&self) -> &str { &self.opened.session }

    /// Whether a message was sent and its turn is not over.
    pub fn works(&self) -> bool { self.waits.values().any(|wait| *wait == Wait::Prompt) }

    fn ask(&mut self, method: &str, params: Value, wait: Wait) -> i64 {
        let id = self.next;
        self.next += 1;
        self.waits.insert(id, wait);
        self.out.push(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    fn tell(&mut self, method: &str, params: Value) { self.out.push(json!({"jsonrpc": "2.0", "method": method, "params": params})); }

    /// Open the old conversation, or a new one.
    pub fn open(&mut self, rules: Rules) {
        self.rules = rules;
        let place = json!({"cwd": self.folder, "mcpServers": self.servers});
        let old = self.rules.resume.clone().filter(|id| !id.trim().is_empty());
        let can = self.hello.loads || self.hello.resumes || self.rules.load_unasked;
        match old {
            Some(id) if can => {
                // Resuming does not repeat the old messages, so it is the shorter way.
                let method = if self.hello.resumes { "session/resume" } else { "session/load" };
                let mut params = place;
                params["sessionId"] = json!(id);
                self.opened.session = id;
                self.ask(method, params, Wait::Load);
            }
            old => {
                self.opened.lost = old.is_some();
                self.ask("session/new", place, Wait::New);
            }
        }
    }

    /// Choose another way of working or model for the next message. It ends like [`Talk::open`],
    /// at once when nothing has to change.
    pub fn work_in(&mut self, modes: Modes, model: Option<String>) -> Vec<Event> {
        self.work_in_with_level(modes, model, None)
    }

    /// Choose another way of working, model, and optional thinking level (`thought_level` config option).
    pub fn work_in_with_level(
        &mut self,
        modes: Modes,
        model: Option<String>,
        thought_level: Option<String>,
    ) -> Vec<Event> {
        (self.rules.modes, self.rules.model, self.rules.thought_level) = (modes, model, thought_level);
        self.settle()
    }

    /// Whether the agent still waits for this answer.
    pub fn waits_for(&self, key: &str) -> bool { self.open.contains_key(key) }

    /// Send a text-only message. Returns the number of the request.
    pub fn prompt(&mut self, text: &str) -> i64 {
        self.prompt_blocks(vec![json!({"type": "text", "text": text})])
    }

    /// Send a message with explicit ACP prompt content blocks (text, image, etc.).
    pub fn prompt_blocks(&mut self, blocks: Vec<Value>) -> i64 {
        self.stopping = false;
        self.calls.clear();
        self.ask("session/prompt", json!({"sessionId": self.opened.session, "prompt": blocks}), Wait::Prompt)
    }

    /// Stop the turn. Every open question of the agent gets the answer that nobody will come.
    /// Returns those questions.
    pub fn cancel(&mut self) -> Vec<String> {
        self.stopping = true;
        let open: Vec<String> = self.open.keys().cloned().collect();
        for key in &open { self.gone(key); }
        self.tell("session/cancel", json!({"sessionId": self.opened.session}));
        open
    }

    /// End the conversation politely. Some agents leave their helpers behind without it. Returns
    /// whether there is anything to say.
    pub fn close(&mut self) -> bool {
        let says = !self.opened.session.is_empty() && self.hello.closes;
        if says {
            let session = self.opened.session.clone();
            let id = self.next;
            self.next += 1;
            self.out.push(json!({"jsonrpc": "2.0", "id": id, "method": "session/close", "params": {"sessionId": session}}));
        }
        says
    }

    /// The person's answer to a step. A yes counts for this one time only: what holds longer is
    /// Eva's to remember. Returns whether the agent still waited for it.
    pub fn decide(&mut self, key: &str, yes: bool) -> bool {
        let Some((_, Open::Permission { yes: allows, no: refuses })) = self.open.get(key) else { return false };
        let choice = if yes { allows.clone() } else { refuses.clone() };
        let outcome = choice.map_or_else(|| json!({"outcome": "cancelled"}), |id| json!({"outcome": "selected", "optionId": id}));
        self.reply(key, json!({"outcome": outcome}));
        true
    }

    /// The person's answers to a form, by the names of its fields. `None` means that they left it.
    pub fn fill(&mut self, key: &str, answers: Option<Map<String, Value>>) -> bool {
        if !matches!(self.open.get(key), Some((_, Open::Form))) { return false; }
        self.reply(key, answers.map_or_else(|| json!({"action": "decline"}), |all| json!({"action": "accept", "content": all})));
        true
    }

    /// Nobody is there to answer.
    pub fn gone(&mut self, key: &str) {
        match self.open.get(key) {
            Some((_, Open::Permission { .. })) => self.reply(key, json!({"outcome": {"outcome": "cancelled"}})),
            Some((_, Open::Form)) => self.reply(key, json!({"action": "cancel"})),
            None => {}
        }
    }

    fn reply(&mut self, key: &str, result: Value) {
        if let Some((id, _)) = self.open.remove(key) { self.out.push(json!({"jsonrpc": "2.0", "id": id, "result": result})); }
    }

    /// One line from the agent. What is no message of the protocol is ignored: some print a note first.
    pub fn feed(&mut self, line: &str) -> Vec<Event> {
        serde_json::from_str::<Value>(line.trim()).map_or_else(|_| Vec::new(), |frame| self.take(&frame))
    }

    pub fn take(&mut self, frame: &Value) -> Vec<Event> {
        match (frame["method"].as_str(), frame.get("id").filter(|id| !id.is_null())) {
            // Both sides count their own requests, so the same number can mean two things. A frame
            // with a method is never an answer.
            (Some(method), Some(id)) => self.asked(method, id, &frame["params"]),
            (Some("session/update"), None) => self.update(&frame["params"]),
            (Some("$/cancel_request"), None) => {
                let key = frame["params"]["requestId"].to_string();
                if self.open.remove(&key).is_some() { vec![Event::Withdrawn(key)] } else { Vec::new() }
            }
            (Some(_), None) => Vec::new(),
            (None, Some(id)) => match id.as_i64().and_then(|id| self.waits.remove(&id)) {
                Some(wait) => self.answered(wait, frame),
                None => Vec::new(),
            },
            (None, None) => Vec::new(),
        }
    }

    fn asked(&mut self, method: &str, id: &Value, params: &Value) -> Vec<Event> {
        let key = id.to_string();
        let ours = params["sessionId"].as_str().is_none_or(|session| session == self.opened.session);
        match method {
            "session/request_permission" => {
                let call = &params["toolCall"];
                let name = call["toolCallId"].as_str().unwrap_or_default().to_string();
                let mut whole = self.calls.get(&name).cloned().unwrap_or_else(|| Call { id: name, ..Call::default() });
                whole.take(call);
                let option = |kind: &str| {
                    let all = params["options"].as_array()?;
                    all.iter().find(|option| option["kind"] == kind)?["optionId"].as_str().map(str::to_string)
                };
                let (yes, no) = (option("allow_once"), option("reject_once"));
                let can_allow = yes.is_some();
                self.open.insert(key.clone(), (id.clone(), Open::Permission { yes, no }));
                if self.stopping || !ours || !self.works() {
                    self.gone(&key);
                    return Vec::new();
                }
                vec![Event::Asks(Permission::of(key, whole, can_allow))]
            }
            "elicitation/create" => {
                self.open.insert(key.clone(), (id.clone(), Open::Form));
                match Form::read(&key, params) {
                    Some(form) if !self.stopping && ours && self.works() => vec![Event::Form(form)],
                    // An address to open is not something that Eva said she could do.
                    _ => {
                        self.fill(&key, None);
                        Vec::new()
                    }
                }
            }
            _ => {
                self.out.push(json!({"jsonrpc": "2.0", "id": id, "error": {"code": NO_SUCH_METHOD, "message": "Method not found"}}));
                Vec::new()
            }
        }
    }

    fn answered(&mut self, wait: Wait, frame: &Value) -> Vec<Event> {
        let result = &frame["result"];
        let failed = frame.get("error").filter(|error| !error.is_null()).map(failure);
        match (wait, failed) {
            (Wait::Hello, Some(why)) => vec![Event::NotOpened(why)],
            (Wait::Hello, None) if result["protocolVersion"].as_i64().is_some_and(|version| version != 1) => {
                vec![Event::NotOpened(Failure::Said("It speaks another version of the Agent Client Protocol than Eva.".into()))]
            }
            (Wait::Hello, None) => {
                let can = &result["agentCapabilities"];
                let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
                self.hello = Hello {
                    name: text(&result["agentInfo"]["name"]),
                    version: text(&result["agentInfo"]["version"]),
                    loads: can["loadSession"].as_bool().unwrap_or(false),
                    resumes: can["sessionCapabilities"]["resume"].is_object(),
                    signs_out: can["auth"]["logout"].is_object(),
                    closes: can["sessionCapabilities"]["close"].is_object(),
                    prompt_images: can["promptCapabilities"]["image"].as_bool().unwrap_or(false),
                };
                vec![Event::Hello(self.hello.clone())]
            }
            (Wait::Load, Some(Failure::SignIn(why))) => vec![Event::NotOpened(Failure::SignIn(why))],
            (Wait::Load, Some(why)) => {
                if !self.rules.or_new { return vec![Event::NotOpened(why)]; }
                self.opened = Opened { lost: true, ..Opened::default() };
                self.ask("session/new", json!({"cwd": self.folder, "mcpServers": self.servers}), Wait::New);
                Vec::new()
            }
            (Wait::New, Some(why)) => vec![Event::NotOpened(why)],
            (Wait::Load | Wait::New, None) => {
                if let Some(id) = result["sessionId"].as_str() { self.opened.session = id.into(); }
                if self.opened.session.trim().is_empty() {
                    return vec![Event::NotOpened(Failure::Said("It did not name the conversation.".into()))];
                }
                self.learn(result);
                self.settle()
            }
            (Wait::Model(model), Some(why)) => vec![Event::NotOpened(match why {
                Failure::SignIn(why) => Failure::SignIn(why),
                _ => Failure::Model(model),
            })],
            (Wait::Mode(_), Some(Failure::SignIn(why))) => vec![Event::NotOpened(Failure::SignIn(why))],
            (Wait::Mode(mode), Some(_)) => vec![Event::NotOpened(Failure::Unasked(mode))],
            (Wait::Model(model), None) => {
                self.learn(result);
                // The older way answers with nothing. The newer one says what counts now.
                if result["configOptions"].is_array() {
                    if self.opened.model.as_deref() != Some(&*model) { return vec![Event::NotOpened(Failure::Model(model))]; }
                } else {
                    // An empty answer means that it took it, so its older list says so from now on.
                    if self.old_models.is_object() { self.old_models["currentModelId"] = json!(model); }
                    self.opened.model = Some(model);
                }
                self.settle()
            }
            (Wait::Mode(mode), None) => {
                self.learn(result);
                if result["configOptions"].is_array() {
                    if self.opened.mode.as_deref() != Some(&*mode) { return vec![Event::NotOpened(Failure::Unasked(mode))]; }
                } else {
                    if self.old_modes.is_object() { self.old_modes["currentModeId"] = json!(mode); }
                    self.opened.mode = Some(mode);
                }
                self.settle()
            }
            (Wait::ThoughtLevel(_), Some(Failure::SignIn(why))) => vec![Event::NotOpened(Failure::SignIn(why))],
            (Wait::ThoughtLevel(_), Some(_)) => {
                self.rules.thought_level = None;
                self.settle()
            }
            (Wait::ThoughtLevel(level), None) => {
                self.learn(result);
                if !result["configOptions"].is_array() {
                    self.opened.thought_level = Some(level);
                }
                self.rules.thought_level = None;
                self.settle()
            }
            (Wait::Prompt, Some(why)) => { self.over(); vec![Event::NotEnded(why)] }
            (Wait::Prompt, None) => {
                self.over();
                let mut events = Vec::new();
                if let Some(usage) = parse_usage(&result["usage"]) {
                    events.push(Event::Usage(usage));
                }
                events.push(Event::Ended(result["stopReason"].as_str().unwrap_or("end_turn").into()));
                events
            }
        }
    }

    /// No question outlives its turn.
    fn over(&mut self) {
        for key in self.open.keys().cloned().collect::<Vec<_>>() { self.gone(&key); }
    }

    fn learn(&mut self, said: &Value) {
        if let Some(options) = said["configOptions"].as_array() { self.options = options.clone(); }
        if said["models"].is_object() { self.old_models = said["models"].clone(); }
        if said["modes"].is_object() { self.old_modes = said["modes"].clone(); }
        let (models, model) = self.offers("model", &self.old_models, "availableModels", "modelId", "currentModelId");
        let (_, mode) = self.offers("mode", &self.old_modes, "availableModes", "id", "currentModeId");
        let (thought_levels, thought_level) = self.offers("thought_level", &Value::Null, "", "", "");
        (self.opened.models, self.opened.model) = (models, model.or(self.opened.model.take()));
        self.opened.mode = mode.or(self.opened.mode.take());
        self.opened.thought_levels = thought_levels;
        self.opened.thought_level = thought_level.or(self.opened.thought_level.take());
    }

    fn option(&self, category: &str) -> Option<&Value> { self.options.iter().find(|option| option["category"] == category) }

    /// What there is to choose, and what counts now.
    fn offers(&self, category: &str, old: &Value, list: &str, id: &str, current: &str) -> (Vec<Offer>, Option<String>) {
        let one = |value: &Value, id: &str| {
            let id = value[id].as_str().filter(|id| !id.is_empty())?;
            Some(Offer { id: id.into(), name: value["name"].as_str().filter(|name| !name.trim().is_empty()).unwrap_or(id).into() })
        };
        if let Some(option) = self.option(category) {
            let all = option["options"].as_array().into_iter().flatten();
            // The choices can stand in groups.
            let flat = all.flat_map(|value| value["options"].as_array().map_or_else(|| vec![value], |group| group.iter().collect()));
            return (flat.filter_map(|value| one(value, "value")).collect(), option["currentValue"].as_str().map(str::to_string));
        }
        let all = old[list].as_array().into_iter().flatten();
        (all.filter_map(|value| one(value, id)).collect(), old[current].as_str().map(str::to_string))
    }

    /// Set the way of working and the model, one after the other, and then say that all is ready.
    fn settle(&mut self) -> Vec<Event> {
        let (modes, _) = self.offers("mode", &self.old_modes, "availableModes", "id", "currentModeId");
        // Some name their ways with an address that ends in the word.
        let is = |id: &str, word: &str| id.eq_ignore_ascii_case(word) || id.rsplit_once('#').is_some_and(|(_, end)| end.eq_ignore_ascii_case(word));
        let among = |id: &str, words: &[&str]| words.iter().any(|word| is(id, word));
        let rule = self.rules.modes;
        let now = self.opened.mode.clone();
        if !now.as_deref().is_some_and(|now| among(now, rule.wanted)) {
            let there = rule.wanted.iter().find_map(|word| modes.iter().find(|mode| is(&mode.id, word))).map(|mode| mode.id.clone());
            let blind = rule.must.then(|| rule.wanted.first().map(|word| word.to_string())).flatten().filter(|_| modes.is_empty());
            if let Some(mode) = there.or(blind) {
                self.set("mode", "session/set_mode", "modeId", &mode, Wait::Mode(mode.clone()));
                return Vec::new();
            }
            let unasked = now.filter(|now| among(now, rule.unasked));
            if rule.must || unasked.is_some() {
                return vec![Event::NotOpened(Failure::Unasked(unasked.unwrap_or_default()))];
            }
        }
        if let Some(model) = self.rules.model.clone().filter(|model| self.opened.model.as_ref() != Some(model)) {
            if !self.opened.models.iter().any(|offer| offer.id == model) { return vec![Event::NotOpened(Failure::Model(model))]; }
            self.set("model", "session/set_model", "modelId", &model, Wait::Model(model.clone()));
            return Vec::new();
        }
        if let Some(level) = self.rules.thought_level.clone().filter(|level| self.opened.thought_level.as_ref() != Some(level)) {
            if self.option("thought_level").is_some() && self.opened.thought_levels.iter().any(|offer| offer.id == level) {
                self.set("thought_level", "session/set_config_option", "value", &level, Wait::ThoughtLevel(level.clone()));
                return Vec::new();
            }
            self.rules.thought_level = None;
        }
        self.ready = true;
        vec![Event::Opened(self.opened.clone())]
    }

    fn set(&mut self, category: &str, method: &str, name: &str, to: &str, wait: Wait) {
        let session = self.opened.session.clone();
        match self.option(category).and_then(|option| option["id"].as_str()).map(str::to_string) {
            Some(option) => self.ask("session/set_config_option", json!({"sessionId": session, "configId": option, "value": to}), wait),
            None => self.ask(method, json!({"sessionId": session, name: to}), wait),
        };
    }

    fn update(&mut self, params: &Value) -> Vec<Event> {
        let said = params.get("update").unwrap_or(params);
        if params["sessionId"].as_str().is_some_and(|session| session != self.opened.session) { return Vec::new(); }
        let kind = said["sessionUpdate"].as_str().or_else(|| said["type"].as_str()).unwrap_or_default();
        match kind {
            "usage_update" => {
                return vec![Event::Usage(parse_usage(said).unwrap_or_default())];
            }
            "config_option_update" => { self.learn(said); return self.still_asks(); }
            "current_mode_update" => {
                self.opened.mode = said["currentModeId"].as_str().or_else(|| said["modeId"].as_str()).map(str::to_string);
                if self.old_modes.is_object() { self.old_modes["currentModeId"] = json!(self.opened.mode); }
                return self.still_asks();
            }
            _ => {}
        }
        // An old conversation comes back message by message. The person has it on the page already.
        if !self.ready { return Vec::new(); }
        match kind {
            "agent_message_chunk" | "agent_thought_chunk" => {
                let text = said["content"]["text"].as_str().or_else(|| said["content"].as_str())
                    .or_else(|| said["delta"].as_str()).or_else(|| said["text"].as_str()).unwrap_or_default();
                match (text.is_empty(), kind == "agent_message_chunk") {
                    (true, _) => Vec::new(),
                    (_, true) => vec![Event::Text(text.into())],
                    (_, false) => vec![Event::Thought(text.into())],
                }
            }
            "tool_call" | "tool_call_update" => {
                let id = said["toolCallId"].as_str().or_else(|| said["id"].as_str()).unwrap_or_default().to_string();
                let known = self.calls.contains_key(&id);
                let call = self.calls.entry(id.clone()).or_insert_with(|| Call { id, ..Call::default() });
                let was_over = call.is_over();
                call.take(said);
                let call = call.clone();
                let over = call.is_over() && !was_over;
                match (known, over) {
                    (false, false) => vec![Event::Started(call)],
                    (false, true) => vec![Event::Started(call.clone()), Event::Finished(call)],
                    (true, true) => vec![Event::Finished(call)],
                    (true, false) => vec![Event::Changed(call)],
                }
            }
            "plan" => {
                let all = said["entries"].as_array().into_iter().flatten();
                let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
                vec![Event::Plan(all.map(|step| (text(&step["content"]), text(&step["status"]))).collect())]
            }
            _ => Vec::new(),
        }
    }

    /// The agent changed its way of working. One without its questions ends the turn.
    fn still_asks(&mut self) -> Vec<Event> {
        let unasked = self.opened.mode.clone().filter(|mode| {
            self.rules.modes.unasked.iter().any(|word| mode.eq_ignore_ascii_case(word) || mode.to_ascii_lowercase().ends_with(&format!("#{word}")))
        });
        match unasked {
            Some(mode) if self.ready => vec![Event::NotEnded(Failure::Unasked(mode))],
            _ => Vec::new(),
        }
    }
}

fn parse_usage(said: &Value) -> Option<Usage> {
    if !said.is_object() {
        return None;
    }
    let cost = said["cost"]["amount"]
        .as_f64()
        .map(|amount| (amount, said["cost"]["currency"].as_str().unwrap_or_default().to_string()));
    let turn_usage = &said["_meta"]["antigravity"]["turnUsage"];
    let num = |a: &str, b: &str| {
        said[a]
            .as_u64()
            .or_else(|| said[b].as_u64())
            .or_else(|| turn_usage[a].as_u64())
            .or_else(|| turn_usage[b].as_u64())
            .unwrap_or(0)
    };
    // Context window occupancy comes from `used`/`size`, never from cumulative `totalTokens`.
    let used = said["used"].as_u64().unwrap_or(0);
    let size = said["size"].as_u64().unwrap_or(0);
    let input_tokens = num("inputTokens", "input_tokens");
    let output_tokens = num("outputTokens", "output_tokens");
    let cached_read_tokens = num("cachedReadTokens", "cached_read_tokens");
    let cached_write_tokens = num("cachedWriteTokens", "cached_write_tokens");
    let any = used > 0
        || size > 0
        || cost.is_some()
        || input_tokens > 0
        || output_tokens > 0
        || cached_read_tokens > 0
        || cached_write_tokens > 0;
    any.then_some(Usage {
        used,
        size,
        cost,
        input_tokens,
        output_tokens,
        cached_read_tokens,
        cached_write_tokens,
    })
}

fn failure(error: &Value) -> Failure {
    let said = plain_error(error);
    // Goose has no sign-in of its own. Without a provider it says so with a general error.
    let not_set_up = said.contains("GOOSE_PROVIDER") || said.contains("Failed to resolve provider");
    if error["code"].as_i64() == Some(SIGN_IN) || not_set_up { Failure::SignIn(said) } else { Failure::Said(said) }
}

/// The words of an error, and what it adds to them.
pub fn plain_error(error: &Value) -> String {
    let said = error["message"].as_str().unwrap_or("It gave no reason.").trim().to_string();
    let data = &error["data"];
    let more = data.as_str().or_else(|| ["message", "details", "error", "reason"].iter().find_map(|name| data[*name].as_str()));
    match more.map(str::trim).filter(|more| !more.is_empty() && !said.contains(more)) {
        Some(more) => format!("{said}: {more}"),
        None => said,
    }
}
