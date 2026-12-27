//! `eva models tune`: how many agents a model server of the person's own can serve at a good speed.
//!
//! Each agent of the measurement works like a real one: it has a long text of its own, gets a piece
//! of about 1,500 tokens more at every step and writes a short answer. Meanwhile some begin anew with
//! a long text that the server has not seen, because reading slows down everybody who writes. A
//! measurement of writing alone promises half as much again as people get.

use std::collections::BTreeMap;
use std::io;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use clap::Args;
use eva_endpoints::{HttpResponse, Transport, UreqTransport};
use eva_harness::{Message, Model, OpenAiClient, OpenAiConfig};
use serde::Serialize;

use crate::{emit_error, format_commas, out_line, print_json, ENDPOINT_KEY_ENV};

#[derive(Args)]
pub(crate) struct TuneArgs {
    /// Address of the server, for example http://127.0.0.1:8080/v1. Without it Eva looks for the one
    /// that runs on this computer.
    address: Option<String>,

    /// The model, when the server has several.
    #[arg(long)]
    model: Option<String>,

    /// Tokens per second that an agent should usually get. Without it 70, or half of what one agent
    /// alone gets when that is less.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    speed: Option<u32>,

    /// Only show what the server counts by itself now. Sends no prompt.
    #[arg(long, conflicts_with = "speed")]
    look: bool,
}

/// How many agents are tried, one after the other.
const TRIED: [usize; 7] = [1, 4, 8, 12, 16, 24, 32];
const GOOD_SPEED: f64 = 70.0;
/// Tokens of the text an agent starts with, of one more piece, and of a conversation that starts anew
/// in between.
const OWN: usize = 6_000;
const PIECE: usize = 1_500;
const ANEW: usize = 20_000;
const ANSWER: u32 = 250;

/// How long it takes. Tests are quicker.
struct Times {
    /// Until every agent has the first word of its first answer.
    start: Duration,
    /// The part that is measured.
    measured: Duration,
    /// After it, for answers that are not complete.
    end: Duration,
}

const TIMES: Times = Times { start: Duration::from_secs(60), measured: Duration::from_secs(12), end: Duration::from_secs(10) };

/// What so many agents at once got.
#[derive(Clone, Debug, Serialize)]
struct Step {
    agents: usize,
    /// Tokens per second of the agent in the middle, of the slowest one, and of all together.
    usual: f64,
    slowest: f64,
    together: f64,
    /// Seconds until the first word of a usual step.
    first_word: f64,
}

/// The server did not manage so many.
#[derive(Serialize)]
struct Failed {
    agents: usize,
    why: String,
}

#[derive(Serialize)]
struct Tuned<'a> {
    address: &'a str,
    model: &'a str,
    server: &'a str,
    steps: Vec<Step>,
    wanted_speed: f64,
    places: usize,
    /// More were not tried, the server has no more, or it failed with more.
    at_least: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<Failed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    window: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    thinking: String,
    others_at_work: usize,
}

pub(crate) fn run(args: &TuneArgs, json: bool) -> io::Result<ExitCode> {
    let own_key = std::env::var(ENDPOINT_KEY_ENV).unwrap_or_default();
    let address = match &args.address {
        Some(address) if !eva_harness::is_nearby(address) => {
            return emit_error("This measures a model server of your own. A service in the internet sets its own limits and would charge you.", json, 2);
        }
        Some(address) => address.clone(),
        None => match eva_endpoints::scan(None).endpoints.as_slice() {
            [one] => one.base.clone(),
            [] => return emit_error("No model server runs on the usual ports of this computer. Give its address: eva models tune ADDRESS", json, 1),
            many => {
                let all: Vec<&str> = many.iter().map(|one| one.base.as_str()).collect();
                return emit_error(&format!("Several model servers run here. Name one: {}", all.join(", ")), json, 2);
            }
        },
    };
    let key = match own_key.trim() {
        "" => crate::serve_cmd::managed_server_key_for_url(&crate::eva_data_dir(), &address).unwrap_or_default(),
        key => key.to_string(),
    };
    let found = match eva_endpoints::probe(&address, &key) {
        Ok(found) => found,
        Err(e) => return emit_error(&e.to_string(), json, 1),
    };
    let model = match (&args.model, found.models.as_slice()) {
        (Some(model), _) => model.clone(),
        (None, [one]) => one.id.clone(),
        (None, []) => return emit_error("The server lists no model. Name it with --model.", json, 1),
        (None, many) => {
            let all: Vec<&str> = many.iter().map(|one| one.id.as_str()).collect();
            return emit_error(&format!("The server has several models. Name one with --model: {}", all.join(", ")), json, 2);
        }
    };
    let counted = || counted(&found.base, &key);
    let before = counted();
    if args.look {
        std::thread::sleep(if before.is_some() { LOOK } else { Duration::ZERO });
        return look(before.as_deref(), counted().as_deref(), json);
    }

    let says = eva_endpoints::loaded_model(&found.base, &model).unwrap_or_default();
    let thinking = eva_turns::decide_effort("", &says.thinking).level;
    let mut config = OpenAiConfig::new(&found.base, &model).with_max_tokens(ANSWER).with_timeout(TIMES.start);
    if !key.is_empty() {
        config = config.with_api_key(&key);
    }
    if !thinking.is_empty() {
        config = config.with_reasoning_effort(&thinking);
    }
    let others_at_work = before.as_deref().and_then(at_work).map_or(0, |(works, waits)| works + waits);
    // vLLM does not say its number, and Eva's guess for it is no limit.
    let limit = says.places.filter(|_| found.kind != "vllm");
    if !json {
        out_line(&format!("Measuring {model} at {}. This takes about a minute.", found.base))?;
        if others_at_work > 0 {
            out_line(&format!("Others use the server now ({others_at_work} requests), so it is faster than these numbers say."))?;
        }
    }
    let client = OpenAiClient::new(config);
    let mut steps: Vec<Step> = Vec::new();
    let (mut talks, mut failed) = (Vec::new(), None);
    let mut wanted = args.speed.map_or(GOOD_SPEED, f64::from);
    for agents in tried(limit) {
        let step = match measure(&client, &mut talks, agents, &TIMES) {
            Ok(step) => step,
            Err(e) if steps.is_empty() => return emit_error(&e, json, 1),
            Err(why) => {
                if !json {
                    out_line(&format!("  {agents:>2} agents: {why}"))?;
                }
                failed = Some(Failed { agents, why });
                break;
            }
        };
        if !json {
            out_line(&line(&step))?;
        }
        if steps.is_empty() && args.speed.is_none() {
            wanted = wanted.min(step.usual / 2.0);
        }
        let enough = step.usual < wanted;
        steps.push(step);
        if enough {
            break;
        }
    }
    let (places, at_least) = best(&steps, wanted);
    let memory_tokens = before.as_deref().and_then(room);
    let result = Tuned {
        address: &found.base, model: &model, server: &found.label, steps, wanted_speed: wanted, places, at_least, failed,
        memory_tokens, window: says.window, thinking, others_at_work,
    };
    if json {
        return print_json(&result);
    }
    for text in advice(&result, limit, &found.kind) {
        out_line(&text)?;
    }
    Ok(ExitCode::SUCCESS)
}

/// A server that says how many places it has is not asked for more.
fn tried(limit: Option<usize>) -> Vec<usize> {
    let limit = limit.unwrap_or(usize::MAX);
    let mut tried: Vec<usize> = TRIED.into_iter().filter(|agents| *agents <= limit).collect();
    if limit < TRIED[TRIED.len() - 1] && tried.last() != Some(&limit) {
        tried.push(limit);
    }
    tried
}

fn line(step: &Step) -> String {
    let Step { agents, usual, slowest, together, first_word } = step;
    let who = if *agents == 1 { " 1 agent ".to_string() } else { format!("{agents:>2} agents") };
    format!("  {who}  usually {usual:>3.0} tokens/s (slowest {slowest:.0}), {together:.0} together, first word after {first_word:.1} s")
}

/// The most agents of which the one in the middle still gets the wanted speed. Between two measured numbers the time per token
/// grows about evenly.
fn best(steps: &[Step], wanted: f64) -> (usize, bool) {
    let enough = steps.iter().take_while(|step| step.usual >= wanted).count();
    let Some(last) = enough.checked_sub(1).map(|at| &steps[at]) else { return (1, false) };
    let Some(slower) = steps.get(enough) else { return (last.agents, true) };
    let (from, to) = (1.0 / last.usual, 1.0 / slower.usual);
    let part = (1.0 / wanted - from) / (to - from);
    let more = part * (slower.agents - last.agents) as f64;
    (last.agents + more.floor() as usize, false)
}

fn advice(found: &Tuned, limit: Option<usize>, kind: &str) -> Vec<String> {
    let Tuned { places, wanted_speed: wanted, .. } = found;
    let agents = if *places == 1 { "1 agent".to_string() } else { format!("{places} agents") };
    let mut said = vec![String::new()];
    said.push(match (&found.failed, found.at_least, limit) {
        (Some(failed), true, _) => format!("Good for {agents} at once. With {} the measurement failed.", failed.agents),
        (_, true, Some(limit)) if limit == *places => {
            format!("The server takes {agents} at once and no more, and they usually get {wanted:.0} tokens per second or more. Started with more places, it could serve more.")
        }
        (_, true, _) => format!("Good for {agents} at once, and maybe for more: they still usually get {wanted:.0} tokens per second or more."),
        (_, false, _) => format!("Good for about {agents} at once. With more, most of them get less than {wanted:.0} tokens per second."),
    });
    if !(found.at_least && limit == Some(*places)) {
        said.push(match kind {
            "llamacpp" => format!("Start the server with -np {places}, and the others wait for their turn."),
            "vllm" => format!("Start the server with --max-num-seqs {places}, and the others wait for their turn."),
            _ => format!("Let the server work on {places} at the same time, if it has such a setting, and the others wait for their turn."),
        });
    }
    if let Some(memory) = found.memory_tokens {
        let share = memory / *places as u64;
        let share = found.window.map_or(share, |window| share.min(window));
        said.push(format!(
            "The server keeps {} tokens of conversations in memory. With {agents} that is about {} for each, and what is longer may be read again.",
            format_commas(memory), format_commas(share / 1_000 * 1_000)
        ));
    }
    if !found.thinking.is_empty() {
        said.push(format!("Thinking level: Eva asks this model for {} by herself. Measured with it.", eva_router::effort_name(&found.thinking)));
    }
    said
}

/// One agent and all that was said to it.
struct Talk {
    messages: Vec<Message>,
    text: Text,
}

/// One answer: when it was asked for, its first and its last piece, and its tokens.
struct Answer {
    agent: usize,
    usual: bool,
    asked: Instant,
    first: Instant,
    last: Instant,
    tokens: f64,
}

/// Lets `agents` work at the same time. Those of the step before go on with their conversations.
fn measure(model: &dyn Model, talks: &mut Vec<Talk>, agents: usize, times: &Times) -> Result<Step, String> {
    while talks.len() < agents {
        let mut text = Text::new(talks.len());
        talks.push(Talk { messages: text.beginning(OWN), text });
    }
    let (ready, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let (begun, answers, failed) = (Mutex::new(None::<Instant>), Mutex::new(Vec::new()), Mutex::new(None::<String>));
    let started = Instant::now();
    let over = |more: Duration| begun.lock().unwrap().is_some_and(|begun| begun.elapsed() >= times.measured + more);
    let working = AtomicUsize::new(agents);
    std::thread::scope(|scope| {
        for (agent, talk) in talks.iter_mut().take(agents).enumerate() {
            let (ready, stop, begun, answers, failed, over, working) = (&ready, &stop, &begun, &answers, &failed, &over, &working);
            scope.spawn(move || {
                for turn in 0.. {
                    if stop.load(Ordering::Relaxed) || over(Duration::ZERO) {
                        break;
                    }
                    // Two of them begin anew, one after the other.
                    let anew = agents > 1 && ((agent == 0 && turn == 1) || (agent == agents / 2 && turn == 2));
                    if anew {
                        talk.messages = talk.text.beginning(ANEW);
                    } else if turn > 0 || talk.messages.len() > 2 {
                        let more = talk.text.piece(PIECE);
                        talk.messages.push(Message::user(more));
                    }
                    let (asked, times_of) = (Instant::now(), Mutex::new((None::<Instant>, Instant::now(), 0usize)));
                    let heard = |piece: &str| {
                        if piece.is_empty() {
                            return;
                        }
                        let mut at = times_of.lock().unwrap();
                        at.1 = Instant::now();
                        at.2 += piece.len();
                        if at.0.is_none() {
                            at.0 = Some(at.1);
                            if turn == 0 && ready.fetch_add(1, Ordering::Relaxed) + 1 == agents {
                                *begun.lock().unwrap() = Some(at.1);
                            }
                        }
                    };
                    let reply = model.complete_stream(&talk.messages, &[], stop, &mut |text| heard(text), &mut |text| heard(text));
                    let (first, last, letters) = *times_of.lock().unwrap();
                    let reply = match reply {
                        Ok(reply) => reply,
                        Err(e) => {
                            // A stopped answer can end with an error, and that one says nothing.
                            if !stop.swap(true, Ordering::Relaxed) {
                                *failed.lock().unwrap() = Some(e.to_string());
                            }
                            break;
                        }
                    };
                    // A stopped answer has no count of its tokens. Four letters are about one.
                    let tokens = reply.usage.map(|usage| usage.completion_tokens as f64).filter(|n| *n > 0.0);
                    let tokens = tokens.unwrap_or(letters as f64 / 4.0);
                    if let Some(first) = first {
                        let usual = turn > 0 && !anew;
                        answers.lock().unwrap().push(Answer { agent, usual, asked, first, last, tokens });
                    }
                    let said = if reply.content.is_empty() { "I go on.".into() } else { reply.content };
                    talk.messages.push(Message::assistant(said, None, Vec::new()));
                }
                working.fetch_sub(1, Ordering::Relaxed);
            });
        }
        while working.load(Ordering::Relaxed) > 0 {
            if over(times.end) || (begun.lock().unwrap().is_none() && started.elapsed() >= times.start) {
                stop.store(true, Ordering::Relaxed);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    if let Some(why) = failed.into_inner().unwrap() {
        return Err(why);
    }
    let begun = begun.into_inner().unwrap();
    let begun = begun.ok_or_else(|| format!("The server needs more than {} seconds to read the texts of so many.", times.start.as_secs()))?;
    count(agents, begun, begun + times.measured, &answers.into_inner().unwrap()).ok_or_else(|| "The answers were too short to measure.".into())
}

fn count(agents: usize, begun: Instant, end: Instant, answers: &[Answer]) -> Option<Step> {
    let mut by_agent = BTreeMap::<usize, (f64, f64)>::new();
    let mut together = 0.0;
    for answer in answers.iter().filter(|a| a.first < end && a.last > begun && a.last > a.first && a.tokens >= 20.0) {
        let took = (answer.last - answer.first).as_secs_f64();
        let inside = (answer.last.min(end) - answer.first.max(begun)).as_secs_f64();
        together += answer.tokens * inside / took;
        let sum = by_agent.entry(answer.agent).or_default();
        *sum = (sum.0 + answer.tokens, sum.1 + took);
    }
    let speeds = sorted(by_agent.values().map(|(tokens, took)| tokens / took));
    let waits = sorted(answers.iter().filter(|a| a.usual || agents == 1).map(|a| (a.first - a.asked).as_secs_f64()));
    Some(Step {
        agents,
        usual: *speeds.get(speeds.len() / 2)?,
        slowest: speeds[0],
        together: together / (end - begun).as_secs_f64(),
        first_word: waits.get(waits.len() / 2).copied().unwrap_or_default(),
    })
}

fn sorted(numbers: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut numbers: Vec<f64> = numbers.collect();
    numbers.sort_by(f64::total_cmp);
    numbers
}

/// Text that looks like a program and that no server has seen, so none of it is in its memory.
struct Text(u64);

impl Text {
    fn new(agent: usize) -> Self {
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
        Self((now ^ ((agent as u64 + 1) << 48)) | 1)
    }

    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }

    /// About so many tokens.
    fn lines(&mut self, tokens: usize) -> String {
        const WORDS: [&str; 24] = [
            "order", "price", "list", "user", "file", "count", "total", "name", "date", "stock", "line", "page", "item", "store",
            "report", "limit", "part", "path", "state", "table", "query", "result", "value", "number",
        ];
        let mut text = String::new();
        for _ in 0..tokens / 22 {
            let mut word = || WORDS[self.next(WORDS.len())];
            let (a, b, c, d, e, f) = (word(), word(), word(), word(), word(), word());
            text += &format!("let {a}_{b} = {c}.{d}({e}, {})?; // the {f} of the {b}\n", self.next(1_000));
        }
        text
    }

    fn beginning(&mut self, tokens: usize) -> Vec<Message> {
        let system = "You are a coding agent. You work in small steps and explain each of them.";
        vec![Message::system(system), Message::user(self.piece(tokens))]
    }

    fn piece(&mut self, tokens: usize) -> String {
        const ASKS: [&str; 3] = [
            "Say in full sentences what these lines do, one after the other.",
            "Write a test for the first of these lines and explain it.",
            "Find the line here that is most likely wrong, and write a better one.",
        ];
        let lines = self.lines(tokens);
        format!("{lines}\n{}", ASKS[self.next(ASKS.len())])
    }
}

/// How long apart the two looks of `--look` are.
const LOOK: Duration = Duration::from_secs(5);

/// The page where the server counts what it does.
fn counted(base: &str, key: &str) -> Option<String> {
    let root = base.trim_end_matches('/').trim_end_matches("/v1");
    let headers = match key {
        "" => BTreeMap::new(),
        key => BTreeMap::from([("Authorization".to_string(), format!("Bearer {key}"))]),
    };
    let HttpResponse { status, body, .. } = UreqTransport.request("GET", &format!("{root}/metrics"), &headers, None, Duration::from_secs(5));
    let page = String::from_utf8_lossy(&body).into_owned();
    (status == 200 && at_work(&page).is_some()).then_some(page)
}

/// The sum of the number called `name`, over every engine and model the server names. A longer name
/// that begins with this one is another number.
fn metric(page: &str, name: &str) -> Option<f64> {
    let number = |line: &str| {
        let rest = line.strip_prefix(name)?;
        let number = if let Some(labels) = rest.strip_prefix('{') { labels.split_once('}')?.1 } else { rest.strip_prefix(' ')? };
        number.trim().parse::<f64>().ok()
    };
    page.lines().filter_map(number).reduce(|a, b| a + b)
}

/// Requests the server works on, and those that wait.
fn at_work(page: &str) -> Option<(usize, usize)> {
    let count = |name: &str| metric(page, name).map(|n| n as usize);
    Some((count("vllm:num_requests_running")?, count("vllm:num_requests_waiting").unwrap_or(0)))
}

/// Tokens of conversations that fit into the memory of vLLM.
fn room(page: &str) -> Option<u64> {
    let line = page.lines().find(|line| line.starts_with("vllm:cache_config_info{"))?;
    line.split_once("kv_cache_size_tokens=\"")?.1.split('"').next()?.parse().ok().filter(|n| *n > 0)
}

#[derive(Serialize)]
struct Look {
    works_on: usize,
    waiting: usize,
    tokens_per_second: f64,
    /// Parts of 1 since the server was started.
    #[serde(skip_serializing_if = "Option::is_none")]
    from_memory: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drafts_right: Option<f64>,
    put_back: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory_tokens: Option<u64>,
}

fn look(before: Option<&str>, now: Option<&str>, json: bool) -> io::Result<ExitCode> {
    let (Some(before), Some(now)) = (before, now) else {
        return emit_error("Only vLLM has a page with such numbers. Without --look, Eva measures the server.", json, 1);
    };
    let look = seen(before, now, LOOK);
    if json {
        return print_json(&look);
    }
    for text in told(&look) {
        out_line(&text)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn seen(before: &str, now: &str, apart: Duration) -> Look {
    let (works_on, waiting) = at_work(now).unwrap_or_default();
    let written = |page| metric(page, "vllm:generation_tokens_total").unwrap_or(0.0);
    let part = |of: &str, all: &str| metric(now, all).filter(|all| *all > 0.0).and_then(|all| Some(metric(now, of)? / all));
    Look {
        works_on,
        waiting,
        tokens_per_second: (written(now) - written(before)).max(0.0) / apart.as_secs_f64(),
        from_memory: part("vllm:prefix_cache_hits_total", "vllm:prefix_cache_queries_total"),
        drafts_right: part("vllm:spec_decode_num_accepted_tokens_total", "vllm:spec_decode_num_draft_tokens_total"),
        put_back: metric(now, "vllm:num_preemptions_total").unwrap_or(0.0) as u64,
        memory_tokens: room(now),
    }
}

fn told(look: &Look) -> Vec<String> {
    let mut said = vec![format!(
        "The server works on {} requests, {} wait, and it writes {:.0} tokens per second for all of them together.",
        look.works_on, look.waiting, look.tokens_per_second
    )];
    if let Some(memory) = look.memory_tokens {
        said.push(format!("It keeps {} tokens of conversations in memory.", format_commas(memory)));
    }
    if let Some(part) = look.from_memory {
        said.push(format!("Since its start it did not have to read {:.0} % of all prompts, because it still held them.", part * 100.0));
    }
    if let Some(part) = look.drafts_right {
        said.push(format!("{:.0} % of the tokens it guessed ahead were right.", part * 100.0));
    }
    if look.put_back > 0 {
        said.push(format!(
            "{} times its memory was full, and it put a request back and began it again. Fewer places or shorter conversations help.",
            format_commas(look.put_back)
        ));
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use eva_harness::{HarnessError, ModelReply, ToolSpec};

    fn step(agents: usize, usual: f64) -> Step {
        Step { agents, usual, slowest: usual, together: usual * agents as f64, first_word: 0.4 }
    }

    #[test]
    fn the_number_of_agents_follows_from_the_speeds() {
        let steps = [step(1, 169.0), step(4, 122.0), step(8, 80.0), step(12, 55.0)];
        assert_eq!(best(&steps, 70.0), (9, false));
        assert_eq!(best(&steps, 100.0), (5, false));
        assert_eq!(best(&steps[..3], 70.0), (8, true), "more were not tried");
        assert_eq!(best(&steps, 200.0), (1, false));
        assert_eq!(best(&[], 70.0), (1, false));
    }

    #[test]
    fn a_server_with_few_places_is_not_asked_for_more() {
        assert_eq!(tried(Some(6)), [1, 4, 6]);
        assert_eq!(tried(Some(4)), [1, 4]);
        assert_eq!(tried(Some(1)), [1]);
        assert_eq!(tried(Some(64)), TRIED);
        assert_eq!(tried(None), TRIED);
    }

    #[test]
    fn the_advice_names_the_setting_and_what_each_agent_can_keep() {
        let found = |places, at_least| Tuned {
            address: "http://127.0.0.1:1/v1", model: "demo", server: "vLLM", steps: Vec::new(), wanted_speed: 70.0, places, at_least, failed: None,
            memory_tokens: Some(1_400_000), window: Some(262_144), thinking: "medium".into(), others_at_work: 0,
        };
        let said = advice(&found(9, false), None, "vllm").join("\n");
        for part in ["Good for about 9 agents at once.", "less than 70 tokens", "with --max-num-seqs 9,", "1,400,000 tokens", "about 155,000 for each", "Medium"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(advice(&found(2, false), None, "vllm").join("\n").contains("about 262,000 for each"), "no more than its window");
        let said = advice(&found(4, true), Some(4), "llamacpp").join("\n");
        assert!(said.contains("The server takes 4 agents at once and no more") && !said.contains("wait for their turn"), "{said}");
        assert!(advice(&found(4, false), Some(8), "llamacpp").join("\n").contains("with -np 4,"));
        let said = advice(&found(4, false), None, "ollama").join("\n");
        assert!(said.contains("work on 4 at the same time") && !said.contains("-np") && !said.contains("--max"), "{said}");
        let broke = Tuned { failed: Some(Failed { agents: 8, why: "no answer".into() }), ..found(4, true) };
        for limit in [None, Some(16)] {
            let said = advice(&broke, limit, "vllm").join("\n");
            assert!(said.contains("Good for 4 agents at once. With 8 the measurement failed") && said.contains("--max-num-seqs 4"), "{said}");
            assert!(!said.contains("maybe for more"), "{said}");
        }
    }

    #[test]
    fn a_look_reads_what_the_server_counted() {
        let page = |written: u32, back: u32| format!(
            "# HELP vllm:num_requests_running text\nvllm:num_requests_running{{engine=\"0\"}} 8.0\nvllm:num_requests_waiting{{engine=\"0\"}} 2.0\n\
             vllm:generation_tokens_total{{engine=\"0\"}} {written}\nvllm:num_preemptions_total{{engine=\"0\"}} {back}\n\
             vllm:prefix_cache_queries_total{{engine=\"0\"}} 200.0\nvllm:prefix_cache_hits_total{{engine=\"0\"}} 190.0\n\
             vllm:cache_config_info{{block_size=\"64\",kv_cache_size_tokens=\"1401605\",engine=\"0\"}} 1.0\n"
        );
        let said = told(&seen(&page(1_000, 0), &page(4_000, 3), Duration::from_secs(5))).join("\n");
        for part in ["works on 8 requests, 2 wait", "writes 600 tokens per second", "1,401,605 tokens", "95 %", "3 times its memory was full"] {
            assert!(said.contains(part), "{part}: {said}");
        }
        assert!(!said.contains("guessed ahead"), "it does not guess: {said}");
        assert!(!told(&seen(&page(0, 0), &page(0, 0), LOOK)).join("\n").contains("was full"));
        assert_eq!((at_work("python_info 1.0\n"), room("vllm:cache_config_info{kv_cache_size_tokens=\"None\"} 1.0\n")), (None, None));
    }

    /// Stop at a known number of requests. The server holds every reply until all
    /// agents have asked, so each batch includes exactly one turn from each agent.
    struct Sample<'a> {
        client: &'a OpenAiClient,
        remaining: AtomicUsize,
    }

    impl Model for Sample<'_> {
        fn complete(&self, messages: &[Message], tools: &[ToolSpec], on_text: &mut dyn FnMut(&str)) -> Result<ModelReply, HarnessError> {
            self.client.complete(messages, tools, on_text)
        }

        fn complete_stream(
            &self, messages: &[Message], tools: &[ToolSpec], stop: &AtomicBool,
            on_text: &mut dyn FnMut(&str), _on_thinking: &mut dyn FnMut(&str),
        ) -> Result<ModelReply, HarnessError> {
            // Prevent the next turn, but let all requests in this batch finish.
            if self.remaining.fetch_sub(1, Ordering::SeqCst) == 1 {
                stop.store(true, Ordering::SeqCst);
            }
            self.complete(messages, tools, on_text)
        }
    }

    fn first_text(stream: &std::net::TcpStream) -> String {
        let mut reader = BufReader::new(stream);
        let (mut line, mut length) = (String::new(), 0);
        while reader.read_line(&mut line).unwrap() > 0 && !line.trim().is_empty() {
            if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = n.trim().parse().unwrap();
            }
            line.clear();
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        body["messages"][1]["content"].as_str().unwrap().to_owned()
    }

    #[test]
    fn agents_work_at_the_same_time_with_texts_the_server_has_not_seen() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let client = OpenAiClient::new(OpenAiConfig::new(url, "demo").with_timeout(Duration::from_secs(10)));
        let server = std::thread::spawn(move || {
            let mut texts = std::collections::BTreeSet::new();
            let mut counts = Vec::new();
            for agents in [1, 4, 4, 4] {
                let mut pending = Vec::new();
                for _ in 0..agents {
                    let stream = listener.accept().unwrap().0;
                    texts.insert(first_text(&stream));
                    pending.push(stream);
                }
                counts.push(texts.len());
                for mut stream in pending {
                    write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
                    for _ in 0..25 {
                        write!(stream, "data: {{\"choices\":[{{\"delta\":{{\"content\":\"word \"}}}}]}}\n\n").unwrap();
                    }
                    write!(stream, "data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"stop\"}}],\"usage\":{{\"prompt_tokens\":9,\"completion_tokens\":50}}}}\n\ndata: [DONE]\n\n").unwrap();
                }
            }
            counts
        });
        let sample = |requests| Sample { client: &client, remaining: AtomicUsize::new(requests) };
        let mut talks = Vec::new();
        let alone = measure(&sample(1), &mut talks, 1, &TIMES).unwrap();
        let batch = sample(3 * 4);
        let four = measure(&batch, &mut talks, 4, &TIMES).unwrap();
        assert_eq!(batch.remaining.load(Ordering::SeqCst), 0, "all three batches reached the server");
        assert_eq!((alone.agents, four.agents), (1, 4));
        assert!(alone.usual > 0.0 && four.slowest > 0.0 && four.slowest <= four.usual, "{alone:?} {four:?}");
        assert_eq!(server.join().unwrap(), [1, 4, 5, 6], "one continues and three join, then two start anew in successive turns");
    }

    #[test]
    fn the_clock_counts_only_the_tokens_written_during_the_measurement() {
        let start = Instant::now();
        let end = start + Duration::from_secs(1);
        let answer = |agent, seconds| Answer {
            agent, usual: true, asked: start, first: start, last: start + Duration::from_secs(seconds), tokens: 100.0,
        };
        let alone = count(1, start, end, &[answer(0, 1)]).unwrap();
        let four = count(4, start, end, &[answer(0, 5), answer(1, 4), answer(2, 2), answer(3, 2)]).unwrap();
        assert_eq!((alone.usual, four.usual, four.slowest, four.together), (100.0, 50.0, 20.0, 145.0));
    }

    #[test]
    fn a_server_that_does_not_answer_says_why() {
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let client = OpenAiClient::new(OpenAiConfig::new(format!("http://{gone}/v1"), "demo"));
        assert!(!measure(&client, &mut Vec::new(), 1, &TIMES).unwrap_err().is_empty());
    }
}
