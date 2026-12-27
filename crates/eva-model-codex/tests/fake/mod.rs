//! A made-up `codex app-server`. It reads a made-up Codex home and plays the steps of a test.

use std::collections::{HashSet, VecDeque};
use std::io::{self, BufRead, BufReader, PipeWriter, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eva_model_codex::{Running, SignIn, Starter};
use serde_json::{json, Value};

/// How this Codex treats the servers and hooks of its home when Eva asks for its own tools only.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Isolates,
    /// Says that it does, and adds them all the same.
    Leaks,
    /// Does not know the request, like an older version.
    Old,
}

/// What the model does next.
pub enum Step {
    Says(&'static str),
    /// Calls by id, tool and arguments.
    Calls(Vec<(&'static str, &'static str, Value)>),
    /// The same, but the answer ends before Codex asks for the results.
    CallsLate(Vec<(&'static str, &'static str, Value)>),
    Fails(Value),
    /// Something that Codex does by itself.
    Does(&'static str, Value),
    AsksApproval,
    Waits,
    Dies,
}

#[derive(Default)]
struct State {
    steps: VecDeque<Step>,
    got: Vec<Value>,
    starts: usize,
    signed_in: bool,
}

#[derive(Clone)]
pub struct Codex {
    kind: Kind,
    pub limits: Value,
    pub account: Value,
    /// What comes of a sign-in: nothing yet, or the end that Codex tells.
    pub login: Option<Value>,
    /// The account that is there when a sign-in worked.
    pub after: Option<Value>,
    state: Arc<Mutex<State>>,
}

impl Codex {
    pub fn new(kind: Kind, steps: Vec<Step>) -> Self {
        let state = State { steps: steps.into(), ..State::default() };
        Self {
            kind,
            limits: json!({"primary": null, "secondary": null}),
            account: json!({"type": "chatgpt", "email": "owner@example.com"}),
            login: None,
            after: None,
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// The parameters of every request with this method, in order.
    pub fn got(&self, method: &str) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        state.got.iter().filter(|m| m["method"] == method).map(|m| m["params"].clone()).collect()
    }

    /// What Eva answered to requests of Codex.
    pub fn answers(&self) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        state.got.iter().filter(|m| m.get("method").is_none()).cloned().collect()
    }

    pub fn starts(&self) -> usize {
        self.state.lock().unwrap().starts
    }
}

impl Starter for Codex {
    fn start(&self, sign_in: &SignIn) -> io::Result<Running> {
        self.state.lock().unwrap().starts += 1;
        let (from_eva, input) = io::pipe()?;
        let (output, to_eva) = io::pipe()?;
        let mut server = Server {
            codex: self.clone(),
            home: sign_in.home.clone(),
            out: to_eva,
            threads: 0,
            waits_for: HashSet::new(),
            tools: json!([]),
        };
        std::thread::spawn(move || {
            for line in BufReader::new(from_eva).lines().map_while(Result::ok) {
                let message: Value = serde_json::from_str(&line).unwrap();
                server.codex.state.lock().unwrap().got.push(message.clone());
                if !server.take(&message) {
                    return;
                }
            }
        });
        Ok(Running { input: Box::new(input), output: Box::new(BufReader::new(output)), end: Box::new(()) })
    }
}

struct Server {
    codex: Codex,
    home: Option<PathBuf>,
    out: PipeWriter,
    threads: usize,
    waits_for: HashSet<String>,
    /// The tools of the conversation, as Eva gave them.
    tools: Value,
}

impl Server {
    /// Handles one line of Eva. `false` ends the program.
    fn take(&mut self, message: &Value) -> bool {
        let Some(method) = message["method"].as_str() else {
            self.waits_for.remove(message["id"].as_str().unwrap_or_default());
            return if self.waits_for.is_empty() { self.play() } else { true };
        };
        let old = self.codex.kind == Kind::Old;
        let result = match method {
            "initialize" => json!({"userAgent": "eva/0.177.4 (Linux 6.17; x86_64) unknown (eva; 1.0.0)"}),
            "account/read" => {
                let signed_in = self.codex.state.lock().unwrap().signed_in;
                json!({"account": self.codex.after.as_ref().filter(|_| signed_in).unwrap_or(&self.codex.account)})
            }
            "account/login/start" if message["params"]["type"] == "chatgpt" => {
                json!({"type": "chatgpt", "loginId": "demo-login", "authUrl": "https://auth.openai.com/oauth/authorize?state=demo"})
            }
            "account/login/start" => json!({"type": "chatgptDeviceCode", "loginId": "demo-login",
                "verificationUrl": "https://auth.openai.com/codex/device", "userCode": "ABCD-1234"}),
            "account/rateLimits/read" => json!({"rateLimits": self.codex.limits}),
            "model/list" => json!({"data": [
                {"model": "demo-large", "displayName": "Demo Large", "isDefault": true, "defaultReasoningEffort": "medium",
                 "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "medium"}, {"reasoningEffort": "high"}]},
                {"model": "demo-hidden", "hidden": true},
            ], "nextCursor": null}),
            "thread/start" => {
                self.threads += 1;
                self.tools = message["params"]["dynamicTools"].clone();
                let mut started = json!({"thread": {"id": self.thread()}, "instructionSources": []});
                if !old {
                    started["isolatedDynamicTools"] = message["params"]["isolatedDynamicTools"].clone();
                }
                started
            }
            "mcpServerStatus/list" => json!({"data": self.own("[mcp_servers.", "name")}),
            "hooks/list" => json!({"data": [{"cwd": "/", "hooks": self.own("[[hooks.", "eventName")}]}),
            "turn/start" => json!({"turn": {"id": "turn"}}),
            _ => json!({}),
        };
        if let Some(id) = message.get("id") {
            self.say(json!({"id": id, "result": result}));
        }
        if let Some(end) = self.codex.login.clone().filter(|_| method == "account/login/start") {
            self.codex.state.lock().unwrap().signed_in = end["success"] == true;
            // Another sign-in of the same program says nothing about this one.
            self.say(json!({"method": "account/login/completed", "params": {"loginId": "another", "success": true}}));
            self.say(json!({"method": "account/login/completed", "params": end}));
        }
        if method == "thread/inject_items" {
            // The real one tells of each item that it was given.
            for item in message["params"]["items"].as_array().into_iter().flatten() {
                self.tell("rawResponseItem/completed", json!({"item": item, "turnId": "given"}));
            }
        }
        if method != "turn/start" {
            return true;
        }
        // For some models the tools come in a group.
        let group = json!([{"type": "namespace", "name": "functions", "tools": self.tools}]);
        self.tell("rawResponseItem/completed", json!({"item": {"type": "additional_tools", "tools": group}}));
        self.play()
    }

    /// The servers or hooks of the made-up home that are part of the conversation.
    fn own(&self, section: &str, key: &str) -> Vec<Value> {
        let config = self.home.as_ref().and_then(|home| std::fs::read_to_string(home.join("config.toml")).ok());
        if self.codex.kind == Kind::Isolates {
            return Vec::new();
        }
        let names = config.iter().flat_map(|text| text.lines()).filter_map(|line| line.strip_prefix(section));
        names.map(|name| json!({key: name.trim_end_matches(']'), "enabled": true})).collect()
    }

    fn thread(&self) -> String {
        format!("thread-{}", self.threads)
    }

    fn say(&mut self, message: Value) {
        let _ = writeln!(self.out, "{message}");
    }

    fn tell(&mut self, method: &str, mut params: Value) {
        params["threadId"] = json!(self.thread());
        self.say(json!({"method": method, "params": params}));
    }

    fn play(&mut self) -> bool {
        let step = self.codex.state.lock().unwrap().steps.pop_front();
        match step.expect("a test asked for more answers than it has") {
            Step::Says(text) => {
                self.tell("item/reasoning/summaryTextDelta", json!({"delta": "Thinking."}));
                let (first, rest) = text.split_at(text.len() / 2);
                self.tell("item/agentMessage/delta", json!({"itemId": "m", "delta": first}));
                self.tell("item/agentMessage/delta", json!({"itemId": "m", "delta": rest}));
                self.tell("item/completed", json!({"item": {"type": "agentMessage", "id": "m", "text": text}}));
                self.used();
                self.tell("turn/completed", json!({"turn": {"status": "completed"}}));
            }
            Step::Calls(calls) => {
                self.calls(&calls);
                self.ask(&calls);
                self.used();
            }
            Step::CallsLate(calls) => {
                self.calls(&calls);
                self.used();
                std::thread::sleep(Duration::from_millis(150));
                self.ask(&calls);
            }
            Step::Fails(error) => self.tell("turn/completed", json!({"turn": {"status": "failed", "error": error}})),
            Step::Does(method, params) => self.tell(method, params),
            Step::AsksApproval => {
                let params = json!({"threadId": self.thread(), "command": "make"});
                self.waits_for.insert("approval".into());
                self.say(json!({"id": "approval", "method": "item/commandExecution/requestApproval", "params": params}));
            }
            Step::Waits => {}
            Step::Dies => return false,
        }
        true
    }

    fn calls(&mut self, calls: &[(&str, &str, Value)]) {
        for (id, tool, arguments) in calls {
            let item = json!({"type": "function_call", "call_id": id, "name": tool, "arguments": arguments.to_string()});
            self.tell("rawResponseItem/completed", json!({"item": item}));
        }
    }

    fn ask(&mut self, calls: &[(&str, &str, Value)]) {
        for (id, tool, arguments) in calls {
            self.waits_for.insert(format!("ask-{id}"));
            let params = json!({"threadId": self.thread(), "callId": id, "tool": tool, "arguments": arguments});
            self.say(json!({"id": format!("ask-{id}"), "method": "item/tool/call", "params": params}));
        }
    }

    fn used(&mut self) {
        let usage = json!({"inputTokens": 100, "cachedInputTokens": 60, "outputTokens": 9, "totalTokens": 109});
        self.tell("rawResponse/completed", json!({"usage": usage}));
    }
}
