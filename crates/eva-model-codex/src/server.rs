//! One running app server: requests with their answers, and what it says about each conversation.

use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::account::ModelInfo;
use crate::conversation::Conversation;
use crate::program::{Running, SignIn, Starter};

/// The longest wait for the answer to a request that needs no model.
const ANSWER: Duration = Duration::from_secs(30);
/// More than any line of a real conversation, so that a broken program cannot fill the memory.
const LONGEST_LINE: u64 = 64 * 1024 * 1024;

/// What [`Server::listen`] takes for news that belong to no conversation, such as those of a sign-in.
pub(crate) const NO_CONVERSATION: &str = "";

/// Why a request got no result.
#[derive(Debug)]
pub(crate) enum Trouble {
    /// The program ended or does not answer.
    Gone,
    /// The program refused the request, in its own words.
    Refused(String),
}

/// What the program says about a conversation.
#[derive(Debug)]
pub(crate) enum Event {
    Says { method: String, params: Value },
    /// The program waits for an answer to this.
    Asks { id: Value, method: String, params: Value },
}

type Answer = Result<Value, Trouble>;

#[derive(Default)]
struct Desk {
    waiting: Mutex<HashMap<i64, Sender<Answer>>>,
    listeners: Mutex<HashMap<String, Sender<Event>>>,
    ended: AtomicBool,
}

pub(crate) struct Server {
    desk: Arc<Desk>,
    input: Mutex<Box<dyn Write + Send>>,
    next: AtomicI64,
    /// Conversations that a later request may go on with, the oldest first.
    pub(crate) idle: Mutex<Vec<Conversation>>,
    pub(crate) models: Mutex<Option<(Instant, Vec<ModelInfo>)>>,
    pub(crate) used: Mutex<Instant>,
    /// Which Codex this is, such as `0.180.0`. Empty when it did not say.
    pub(crate) version: String,
    _end: Mutex<Box<dyn Send>>,
}

pub(crate) fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Server {
    pub(crate) fn start(starter: &dyn Starter, sign_in: &SignIn) -> std::io::Result<Self> {
        let Running { input, output, end } = starter.start(sign_in)?;
        let desk = Arc::new(Desk::default());
        let reader = Arc::clone(&desk);
        std::thread::spawn(move || reader.read(output));
        let mut server = Self {
            desk,
            input: Mutex::new(input),
            next: AtomicI64::new(1),
            idle: Mutex::default(),
            models: Mutex::default(),
            used: Mutex::new(Instant::now()),
            version: String::new(),
            _end: Mutex::new(end),
        };
        let hello = json!({
            "clientInfo": {"name": "eva", "title": "Eva", "version": env!("CARGO_PKG_VERSION")},
            "capabilities": {"experimentalApi": true},
        });
        let hello = server.call("initialize", hello).map_err(|_| std::io::Error::other("Codex did not start its app server"))?;
        // `eva/0.180.0 (Linux ...)`: the name of the caller, and Codex' own version.
        let agent = hello["userAgent"].as_str().unwrap_or_default().split_whitespace().next().unwrap_or_default();
        server.version = agent.split_once('/').map_or("", |(_, version)| version).chars().take(40).collect();
        server.write(&json!({"method": "initialized"}));
        Ok(server)
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.desk.ended.load(Ordering::Acquire)
    }

    pub(crate) fn call(&self, method: &str, params: Value) -> Answer {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tell, answer) = channel();
        lock(&self.desk.waiting).insert(id, tell);
        self.write(&json!({"id": id, "method": method, "params": params}));
        // The program may have ended before the line above added this request.
        if self.has_ended() {
            lock(&self.desk.waiting).remove(&id);
            return Err(Trouble::Gone);
        }
        let answer = answer.recv_timeout(ANSWER);
        lock(&self.desk.waiting).remove(&id);
        answer.unwrap_or(Err(Trouble::Gone))
    }

    pub(crate) fn answer(&self, id: &Value, result: Value) {
        self.write(&json!({"id": id, "result": result}));
    }

    pub(crate) fn refuse(&self, id: &Value) {
        self.write(&refusal(id));
    }

    pub(crate) fn listen(&self, conversation: &str) -> Receiver<Event> {
        let (tell, events) = channel();
        lock(&self.desk.listeners).insert(conversation.to_string(), tell);
        events
    }

    /// Nobody waits for this conversation any more. The program may forget it.
    pub(crate) fn forget(&self, conversation: &str) {
        lock(&self.desk.listeners).remove(conversation);
        self.tell("thread/unsubscribe", json!({"threadId": conversation}));
    }

    /// A request whose answer nobody waits for.
    pub(crate) fn tell(&self, method: &str, params: Value) {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.write(&json!({"id": id, "method": method, "params": params}));
    }

    /// Stops the model without waiting for the program to say that it did.
    pub(crate) fn interrupt(&self, conversation: &str, turn: &str) {
        self.tell("turn/interrupt", json!({"threadId": conversation, "turnId": turn}));
    }

    fn write(&self, message: &Value) {
        let mut line = message.to_string();
        line.push('\n');
        let mut input = lock(&self.input);
        if input.write_all(line.as_bytes()).and_then(|()| input.flush()).is_err() {
            self.desk.close();
        }
    }
}

fn refusal(id: &Value) -> Value {
    json!({"id": id, "error": {"code": -32601, "message": "Eva does not offer this."}})
}

impl Desk {
    fn read(&self, mut output: Box<dyn BufRead + Send>) {
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = (&mut output).take(LONGEST_LINE).read_until(b'\n', &mut line);
            if !matches!(read, Ok(1..)) || line.last() != Some(&b'\n') {
                return self.close();
            }
            if let Ok(message) = serde_json::from_slice(&line) {
                self.sort(message);
            }
        }
    }

    fn sort(&self, mut message: Value) {
        let Some(method) = message["method"].as_str().map(str::to_string) else {
            let Some(tell) = message["id"].as_i64().and_then(|id| lock(&self.waiting).remove(&id)) else { return };
            let _ = tell.send(match message.get("error") {
                Some(error) => Err(Trouble::Refused(error["message"].as_str().unwrap_or_default().to_string())),
                None => Ok(message["result"].take()),
            });
            return;
        };
        let params = message["params"].take();
        let listeners = lock(&self.listeners);
        let Some(tell) = listeners.get(params["threadId"].as_str().unwrap_or(NO_CONVERSATION)) else { return };
        let _ = tell.send(match message.get("id") {
            Some(id) => Event::Asks { id: id.clone(), method, params },
            None => Event::Says { method, params },
        });
    }

    /// Wakes everyone who waits for the program.
    fn close(&self) {
        self.ended.store(true, Ordering::Release);
        lock(&self.waiting).clear();
        lock(&self.listeners).clear();
    }
}
