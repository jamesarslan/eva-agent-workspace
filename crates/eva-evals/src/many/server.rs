//! A scripted model server that lets many agents grow a long conversation and then answers slowly.
//!
//! It speaks the OpenAI chat format on loopback. A request whose text says "Start N measuring jobs"
//! is told to hand them out to sub-agents. A request with "Measuring job N" runs a command, reads
//! files and writes text until its conversation is long enough. At three [`Phase`]s the server
//! stops answering until it is told to go on, so that every agent is caught in the same moment.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The window the server says it has. No agent may shorten its conversation while it is measured.
const WINDOW: u64 = 262_144;
/// A helper of Eva may use 30 calls, so the conversation must be long after this many steps.
const MAX_STEPS: usize = 15;
/// Letters of text the model writes in each step, sent in pieces of one token. It writes more when
/// the tools of an agent give it little.
const WRITES: usize = 6_000;
const WRITES_MOST: usize = 30_000;

/// A moment in which all agents are held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Right after a command with a long output and a big file.
    Outputs,
    /// The conversation is long and the server has not sent a word yet.
    Waiting,
    /// The server has sent a part of the answer and thinks on.
    Answering,
}

impl Phase {
    pub const ALL: [Self; 3] = [Self::Outputs, Self::Waiting, Self::Answering];

    pub fn name(self) -> &'static str {
        match self {
            Self::Outputs => "outputs",
            Self::Waiting => "waiting",
            Self::Answering => "answering",
        }
    }
}

/// What the server has seen, for the program that measures.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// How many agents are held in each phase now.
    pub held: BTreeMap<Phase, usize>,
    /// Jobs that got their last answer.
    pub finished: usize,
    /// Model requests so far.
    pub requests: usize,
    /// The most requests that were being answered at one time.
    pub most_at_once: usize,
    /// Tokens of the long conversations, on average.
    pub tokens: u64,
}

#[derive(Default)]
struct Seen {
    held: BTreeMap<Phase, usize>,
    open: BTreeSet<Phase>,
    finished: BTreeSet<usize>,
    long: BTreeMap<usize, u64>,
    requests: usize,
    busy: usize,
    most_at_once: usize,
}

struct Server {
    seen: Mutex<Seen>,
    changed: Condvar,
    tokens: u64,
    places: usize,
}

/// Answer on `listener` until the program ends.
pub fn serve(listener: TcpListener, tokens: u64, places: usize) {
    let server = Arc::new(Server { seen: Mutex::default(), changed: Condvar::new(), tokens, places });
    for stream in listener.incoming().flatten() {
        let server = Arc::clone(&server);
        // A connection that cannot be served is closed, which its owner sees.
        let _ = std::thread::Builder::new().stack_size(512 * 1024).spawn(move || server.answer(stream));
    }
}

impl Server {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn answer(&self, stream: TcpStream) -> std::io::Result<()> {
        let _ = stream.set_nodelay(true);
        let mut reader = BufReader::new(stream);
        let Some((method, path, body)) = read_request(&mut reader)? else { return Ok(()) };
        let mut stream = reader.into_inner();
        match (method.as_str(), path.as_str()) {
            ("GET", "/v1/models") => reply(&mut stream, 200, &json!({"object": "list", "data": [
                {"id": "demo-model", "object": "model", "owned_by": "llamacpp", "meta": {"n_ctx_train": WINDOW}}]})),
            ("GET", "/props") => reply(&mut stream, 200, &json!({
                "default_generation_settings": {"n_ctx": WINDOW}, "total_slots": self.places,
                "chat_template_caps": {"supports_tools": true, "supports_tool_calls": true}})),
            ("GET", "/slots") => {
                let busy = self.seen().busy;
                let slots: Vec<_> = (0..self.places)
                    .map(|id| json!({"id": id, "n_ctx": WINDOW, "is_processing": id < busy, "next_token": {"n_decoded": 1}}))
                    .collect();
                reply(&mut stream, 200, &json!(slots))
            }
            ("GET", "/measure/state") => {
                let seen = self.seen();
                let state = State {
                    held: seen.held.clone(),
                    finished: seen.finished.len(),
                    requests: seen.requests,
                    most_at_once: seen.most_at_once,
                    tokens: seen.long.values().sum::<u64>() / seen.long.len().max(1) as u64,
                };
                drop(seen);
                reply(&mut stream, 200, &json!(state))
            }
            ("POST", go) if go.starts_with("/measure/go/") => {
                let phase = Phase::ALL.into_iter().find(|p| go.ends_with(p.name()));
                self.seen().open.extend(phase);
                self.changed.notify_all();
                reply(&mut stream, 200, &json!({}))
            }
            ("POST", "/v1/chat/completions") => {
                let number = {
                    let mut seen = self.seen();
                    seen.requests += 1;
                    seen.busy += 1;
                    seen.most_at_once = seen.most_at_once.max(seen.busy);
                    seen.requests
                };
                let sent = self.chat(&mut stream, &body, number);
                self.seen().busy -= 1;
                sent
            }
            _ => reply(&mut stream, 404, &json!({"error": {"message": "not found"}})),
        }
    }

    /// Stop here until the measuring program says to go on.
    fn hold(&self, phase: Phase) {
        let mut seen = self.seen();
        if seen.open.contains(&phase) {
            return;
        }
        *seen.held.entry(phase).or_default() += 1;
        while !seen.open.contains(&phase) {
            seen = self.changed.wait_timeout(seen, Duration::from_secs(1)).unwrap_or_else(|e| e.into_inner()).0;
        }
        *seen.held.entry(phase).or_default() -= 1;
    }

    fn chat(&self, stream: &mut TcpStream, body: &[u8], number: usize) -> std::io::Result<()> {
        let tokens = body.len() as u64 / 4;
        let request: Value = serde_json::from_slice(body).unwrap_or_default();
        let talk = Talk::read(&request);
        let mut out = Stream::begin(stream, number)?;
        match talk.wants {
            Wants::Nothing => out.text("Done.")?,
            Wants::Start { count: 0, .. } => {
                self.hold(Phase::Waiting);
                self.hold(Phase::Answering);
                out.text("Nothing to start.")?;
            }
            Wants::Start { first, count } => match hand_out(&talk, first, count) {
                Some(calls) => out.calls(&calls)?,
                None => out.text("All jobs have reported.")?,
            },
            Wants::Job(n) => {
                if talk.step == 2 {
                    self.hold(Phase::Outputs);
                }
                if tokens < self.tokens && talk.step < MAX_STEPS {
                    if let Some(calls) = work(&talk, n) {
                        let behind = (self.tokens * talk.step as u64 / (MAX_STEPS - 1) as u64).saturating_sub(tokens) as usize;
                        out.text(&prose(n, talk.step, (WRITES + behind * 4).min(WRITES_MOST)))?;
                        return out.calls(&calls).and_then(|()| out.end(tokens));
                    }
                }
                self.seen().long.insert(n, tokens);
                self.hold(Phase::Waiting);
                out.thinking(&prose(n, talk.step, WRITES))?;
                self.hold(Phase::Answering);
                out.text(&format!("Job {n} is done."))?;
                self.seen().finished.insert(n);
            }
        }
        out.end(tokens)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wants {
    Start { first: usize, count: usize },
    Job(usize),
    Nothing,
}

/// The parts of a request that decide the next answer.
struct Talk {
    wants: Wants,
    /// Answers of the model that are in the conversation already.
    step: usize,
    /// Names of the offered tools, and whether their schema mentions a word.
    tools: Vec<(String, String)>,
    /// The text of all results and messages, to see which jobs reported.
    reported: usize,
}

impl Talk {
    fn read(request: &Value) -> Self {
        let messages = request["messages"].as_array().map(Vec::as_slice).unwrap_or_default();
        let from = |role: &str| {
            let role = role.to_string();
            messages.iter().filter(move |m| m["role"] == role.as_str()).map(|m| m["content"].to_string())
        };
        let tools: Vec<_> = request["tools"].as_array().into_iter().flatten()
            .filter_map(|t| Some((t["function"]["name"].as_str()?.to_string(), t["function"]["parameters"].to_string())))
            .collect();
        // The person's words come first: an agent may repeat them in its instructions.
        let wants = match from("user").chain(from("system")).find_map(|text| wanted(&text)) {
            Some(wants) if !tools.is_empty() => wants,
            _ => Wants::Nothing,
        };
        let reported = messages.iter().filter(|m| m["role"] != "assistant")
            .map(|m| m["content"].to_string().matches(" is done.").count()).sum();
        Self { wants, step: messages.iter().filter(|m| m["role"] == "assistant").count(), tools, reported }
    }

    fn tool(&self, names: &[&str]) -> Option<(&str, &str)> {
        names.iter().find_map(|name| self.tools.iter().find(|(tool, _)| tool == name))
            .map(|(name, schema)| (name.as_str(), schema.as_str()))
    }
}

fn wanted(text: &str) -> Option<Wants> {
    let number = |after: &str| {
        let rest = &text[text.find(after)? + after.len()..];
        let digits = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        rest[..digits].parse::<usize>().ok()
    };
    if let Some(count) = number("Start measuring jobs: ") {
        return Some(Wants::Start { count, first: number("first number: ").unwrap_or(1) });
    }
    number("Measuring job ").map(Wants::Job)
}

/// The words that make an agent start sub-agents, understood by [`wanted`].
pub fn start_words(first: usize, count: usize) -> String {
    format!("Start measuring jobs: {count}, first number: {first}. Give each one to its own sub-agent, all at the same time.")
}

/// The words of one job.
pub fn job_words(n: usize) -> String {
    format!("Measuring job {n}. Carry out the steps of this job.")
}

type Call = (String, Value);

/// The calls that start the sub-agents, in the form the program's own tool wants.
fn hand_out(talk: &Talk, first: usize, count: usize) -> Option<Vec<Call>> {
    let jobs = first..first + count;
    if talk.step > 0 {
        // Some programs start sub-agents in the background, and the parent waits with a tool.
        let (wait, _) = talk.tool(&["wait"])?;
        return (talk.reported < count && talk.step < 200).then(|| vec![(wait.to_string(), json!({}))]);
    }
    if let Some((tool, _)) = talk.tool(&["delegate"]) {
        return Some(jobs.map(|n| (tool.to_string(), json!({"instructions": job_words(n)}))).collect());
    }
    let (tool, schema) = talk.tool(&["task"])?;
    let args = if schema.contains("solutionSpace") {
        json!({"context": "Measuring memory.", "tasks": jobs
            .map(|n| json!({"task": job_words(n), "solutionSpace": "one fix"})).collect::<Vec<_>>()})
    } else {
        json!({"tasks": jobs.map(job_words).collect::<Vec<_>>()})
    };
    Some(vec![(tool.to_string(), args)])
}

/// One step of a job: first the long command output, then the big file, then small files.
fn work(talk: &Talk, n: usize) -> Option<Vec<Call>> {
    let shell = |command: String| {
        talk.tool(&["run_shell", "shell", "bash"]).map(|(tool, _)| (tool.to_string(), json!({"command": command})))
    };
    let read = |path: String| match talk.tool(&["read_file", "read"]) {
        Some((tool, _)) => Some((tool.to_string(), json!({"path": path}))),
        None => shell(format!("cat {path}")),
    };
    let calls: Vec<_> = match talk.step {
        0 => vec![shell("cat output.txt".into()).or_else(|| read("output.txt".into()))],
        1 => vec![read("big.txt".into())],
        step => (0..2).map(|k| read(format!("part-{}.txt", ((n + step) * 2 + k) % super::PARTS))).collect(),
    };
    calls.into_iter().collect()
}

/// Text that is different in every step, so that no agent takes it for a loop.
fn prose(n: usize, step: usize, length: usize) -> String {
    let mut text = String::with_capacity(length + 80);
    let mut line = 0;
    while text.len() < length {
        line += 1;
        text.push_str(&format!("Job {n} looked at point {line} of step {step} and noted value {}.\n", (n * 31 + step * 17 + line * 7919) % 99_991));
    }
    text
}

struct Stream<'a> {
    to: std::io::BufWriter<&'a mut TcpStream>,
    written: u64,
    /// Makes the ids of its calls different from those of every other answer.
    number: usize,
    finish: &'static str,
}

impl<'a> Stream<'a> {
    fn begin(stream: &'a mut TcpStream, number: usize) -> std::io::Result<Self> {
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n")?;
        Ok(Self { to: std::io::BufWriter::new(stream), written: 0, number, finish: "stop" })
    }

    fn chunk(&mut self, delta: &Value) -> std::io::Result<()> {
        write!(self.to, "data: {}\n\n", json!({"id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1, "model": "demo-model",
            "choices": [{"index": 0, "delta": delta, "finish_reason": null}]}))
    }

    /// `text` in pieces of about one token, as a real server sends it.
    fn pieces(&mut self, field: &str, text: &str) -> std::io::Result<()> {
        for piece in text.as_bytes().chunks(4) {
            self.written += 1;
            self.chunk(&json!({field: String::from_utf8_lossy(piece)}))?;
        }
        self.to.flush()
    }

    fn text(&mut self, text: &str) -> std::io::Result<()> {
        self.pieces("content", text)
    }

    fn thinking(&mut self, text: &str) -> std::io::Result<()> {
        self.pieces("reasoning_content", text)
    }

    fn calls(&mut self, calls: &[Call]) -> std::io::Result<()> {
        for (index, (name, args)) in calls.iter().enumerate() {
            self.chunk(&json!({"tool_calls": [{"index": index, "id": format!("call_{}_{index}", self.number), "type": "function",
                "function": {"name": name, "arguments": args.to_string()}}]}))?;
        }
        self.finish = "tool_calls";
        Ok(())
    }

    fn end(&mut self, tokens: u64) -> std::io::Result<()> {
        write!(self.to, "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"index": 0, "delta": {}, "finish_reason": self.finish}]}),
            json!({"choices": [], "usage": {"prompt_tokens": tokens, "completion_tokens": self.written, "total_tokens": tokens + self.written}}))?;
        self.to.flush()
    }
}

/// Method, path and body, or nothing when the other side hung up.
fn read_request(reader: &mut impl BufRead) -> std::io::Result<Option<(String, String, Vec<u8>)>> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }
    let mut words = line.split_whitespace().map(str::to_string);
    let (method, path) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    let mut length = 0;
    let mut chunked = false;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
        let (name, value) = line.split_once(':').unwrap_or_default();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().unwrap_or(0);
        }
        chunked |= name.eq_ignore_ascii_case("transfer-encoding") && value.trim().eq_ignore_ascii_case("chunked");
    }
    let mut body = Vec::new();
    while chunked {
        line.clear();
        reader.read_line(&mut line)?;
        let size = u64::from_str_radix(line.trim(), 16).unwrap_or(0);
        reader.by_ref().take(size).read_to_end(&mut body)?;
        line.clear();
        reader.read_line(&mut line)?;
        chunked = size > 0;
    }
    if length > 0 {
        reader.by_ref().take(length).read_to_end(&mut body)?;
    }
    Ok(Some((method, path, body)))
}

fn reply(stream: &mut TcpStream, code: u16, body: &Value) -> std::io::Result<()> {
    let body = body.to_string();
    write!(stream, "HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        if code == 200 { "OK" } else { "Not Found" }, body.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(message: &str, tools: &[(&str, &str)], answers: usize) -> Talk {
        let mut messages = vec![json!({"role": "user", "content": message})];
        messages.extend((0..answers).map(|_| json!({"role": "assistant", "content": "x"})));
        let tools: Vec<_> = tools.iter()
            .map(|(name, field)| json!({"function": {"name": name, "parameters": {"properties": {*field: {}}}}})).collect();
        Talk::read(&json!({"messages": messages, "tools": tools}))
    }

    #[test]
    fn sub_agents_are_started_in_the_form_each_tool_wants() {
        let words = start_words(5, 2);
        let eva = hand_out(&talk(&words, &[("task", "tasks")], 0), 5, 2).unwrap();
        assert_eq!(eva, [("task".to_string(), json!({"tasks": [job_words(5), job_words(6)]}))]);
        let goose = hand_out(&talk(&words, &[("delegate", "instructions")], 0), 5, 2).unwrap();
        assert_eq!(goose.len(), 2);
        assert_eq!(goose[1].1["instructions"], job_words(6));
        let omp = hand_out(&talk(&words, &[("task", "solutionSpace"), ("wait", "x")], 0), 5, 2).unwrap();
        assert_eq!(omp[0].1["tasks"][0]["task"], job_words(5));
        // Later it waits when there is a tool for that, and otherwise it is done.
        assert_eq!(hand_out(&talk(&words, &[("task", "solutionSpace"), ("wait", "x")], 1), 5, 2).unwrap()[0].0, "wait");
        assert!(hand_out(&talk(&words, &[("task", "tasks")], 1), 5, 2).is_none());
    }

    #[test]
    fn a_request_says_what_it_wants() {
        assert_eq!(talk(&start_words(9, 4), &[("task", "tasks")], 0).wants, Wants::Start { first: 9, count: 4 });
        assert_eq!(talk(&job_words(12), &[("read_file", "path")], 0).wants, Wants::Job(12));
        // Without tools it is a side question, such as one for a title.
        assert_eq!(talk(&job_words(12), &[], 0).wants, Wants::Nothing);
        assert_eq!(talk("Hello", &[("read_file", "path")], 0).wants, Wants::Nothing);
    }
}
