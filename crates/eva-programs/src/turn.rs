//! Shared turn execution for ACP agents (all 8 ACP programs + `agy acp`) and Claude Code,
//! parameterized by a small [`TurnHost`] trait that the daemon and the folder CLI each implement.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use eva_acp::{Call, Event, Failure, Form, Offer, Permission, Rules, Talk, Usage};
use serde_json::{json, Map, Value};

use crate::catalog::Agent;
use crate::probe::SignIn;
use crate::process::{
    acp_command, is_plan_limit, is_sign_in_error, name_of, one_line, sentence, signed_out, step,
    without_folder, Halt, Next, Pipe, Step, ANSWERS, LATE_WORDS, NO_SKIPPING,
};
use crate::words::{acp_file_path, acp_step_summary, is_new_file};

/// One base64-encoded image attachment sent alongside a prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageBlock {
    pub name: String,
    pub mime_type: String,
    pub data_base64: String,
}

const SILENCE: Duration = Duration::from_secs(300);
const STOPS: Duration = Duration::from_secs(3);

/// Streaming updates emitted while a vendor program works on a turn.
#[derive(Clone, Debug)]
pub enum TurnUpdate {
    Doing(String),
    Text(String),
    Thought(String),
    StepStarted { id: String, tool: &'static str, summary: String },
    StepChanged { id: String, tool: &'static str, summary: String },
    StepFinished {
        id: String,
        tool: &'static str,
        summary: String,
        failed: bool,
        output: String,
        allowed_by_hand: bool,
    },
    Plan(Vec<(String, String)>),
    Usage(Usage),
    RateLimit(Value),
    Notice(TurnNotice),
    /// Periodic loop tick so callers can flush progress notifications while waiting on approvals.
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnNotice {
    pub kind: &'static str,
    pub text: String,
}

impl TurnNotice {
    pub fn new(kind: &'static str, text: impl Into<String>) -> Self {
        Self { kind, text: text.into() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    SignIn,
    PlanLimit,
    Model,
    Unasked,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnError {
    pub kind: ErrorKind,
    pub message: String,
}

impl TurnError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
}

impl std::fmt::Display for TurnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TurnError {}

#[derive(Clone, Debug, Default)]
pub struct TurnOutcome {
    pub answer: String,
    pub model_used: String,
    pub session: String,
    pub cancelled: bool,
    pub usage: Option<Usage>,
    pub notices: Vec<TurnNotice>,
    pub rate_limit_events: Vec<Value>,
    pub stop_reason: String,
}

/// What only the caller (the daemon or the folder CLI) knows: how to judge/ask about a step,
/// present a question form, and record discovered sign-in/model state.
pub trait TurnHost: Send + Sync {
    /// Judge and, if needed, ask the person about `step`.
    /// Must stop waiting when `gone` becomes `true`.
    /// Returns `(allowed, allowed_by_hand)`.
    fn approve(&self, step: &Step, gone: Arc<AtomicBool>) -> (bool, bool);

    /// Present a structured question form to the person. Returns `None` if cancelled or declined.
    fn ask_form(
        &self,
        form: &Form,
        program_label: &str,
        gone: Arc<AtomicBool>,
    ) -> Option<Map<String, Value>>;

    /// Whether this host can show structured question forms.
    fn supports_forms(&self) -> bool {
        true
    }

    /// Optional periodic hook called on the turn loop (e.g. flushing daemon UI progress).
    fn tick(&self) {}

    /// Record sign-in status observed during a turn.
    fn note_sign_in(&self, _bin: &Path, _sign_in: SignIn) {}

    /// Record models reported by an ACP agent when its session opened.
    fn note_models(&self, _bin: &Path, _models: &[Offer]) {}

    /// Drain any notices accumulated by the host's approval gate during the turn.
    fn drain_notices(&self) -> Vec<TurnNotice> {
        Vec::new()
    }
}

pub struct AcpTurnRequest<'a> {
    pub agent: Agent,
    pub bin: &'a Path,
    pub folder: &'a Path,
    /// When `Some`, enforce folder trust rules from this data dir before starting the agent.
    pub trust_data: Option<&'a Path>,
    pub eva_version: &'a str,
    /// Read-only / "Plans only" mode.
    pub only_looks: bool,
    pub model: Option<&'a str>,
    /// Optional effort level (used by Antigravity `agy acp` to match `<model>-<effort>` offers).
    pub effort: Option<&'a str>,
    /// Existing agent session ID and the short (non-repeated) prompt when continuing a session.
    pub goes_on: Option<(&'a str, &'a str)>,
    /// Full prompt (with handover / recent context when starting a fresh session).
    pub prompt: &'a str,
    /// Optional picture attachments sent when the agent advertises `promptCapabilities.image`.
    pub images: &'a [ImageBlock],
    pub cancel: &'a AtomicBool,
}

pub struct ClaudeTurnRequest<'a> {
    pub bin: &'a Path,
    pub folder: &'a Path,
    pub data_dir: Option<&'a Path>,
    pub only_looks: bool,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub resume_session: Option<&'a str>,
    pub prompt: &'a str,
    /// Optional picture attachments sent as Claude `image` content blocks.
    pub images: &'a [ImageBlock],
    pub cancel: &'a AtomicBool,
}

enum Job {
    Step(Box<Permission>),
    Form(Form),
}

impl Job {
    fn key(&self) -> &str {
        match self {
            Self::Step(ask) => &ask.key,
            Self::Form(form) => &form.key,
        }
    }
}

enum Answer {
    Step(bool, bool),
    Form(Option<Map<String, Value>>),
}

struct Asking {
    job: Job,
    gone: Arc<AtomicBool>,
    answer: mpsc::Receiver<Answer>,
}

/// Run one turn against Claude Code via `--input-format stream-json --output-format stream-json`
/// and `--permission-prompt-tool stdio`.
pub fn run_claude_turn(
    req: ClaudeTurnRequest<'_>,
    host: Arc<dyn TurnHost>,
    emit: &mut dyn FnMut(TurnUpdate),
) -> Result<TurnOutcome, TurnError> {
    if eva_acp::skips_questions(req.prompt) {
        return Err(TurnError::new(ErrorKind::Failed, NO_SKIPPING));
    }
    crate::claude::run_turn(req, host, emit)
}

/// Run one turn against any ACP agent (`Agent::Acp(_)` or `Agent::Antigravity` via `agy acp`).
pub fn run_acp_turn(
    req: AcpTurnRequest<'_>,
    host: Arc<dyn TurnHost>,
    emit: &mut dyn FnMut(TurnUpdate),
) -> Result<TurnOutcome, TurnError> {
    let agent = req.agent;
    let name = agent.label();
    if eva_acp::skips_questions(req.prompt)
        || req.goes_on.is_some_and(|(_, short)| eva_acp::skips_questions(short))
    {
        return Err(TurnError::new(ErrorKind::Failed, NO_SKIPPING));
    }
    let modes = if req.only_looks {
        agent.looks().ok_or_else(|| {
            TurnError::new(
                ErrorKind::Unasked,
                format!(
                    "{name} has no way of working that only reads, so it does not answer here. Choose another agent, or let this chat make changes."
                ),
            )
        })?
    } else {
        agent.asks()
    };

    let mut cmd = acp_command(agent, req.bin, req.folder);
    if let Some(data) = req.trust_data {
        without_folder(data, agent, req.folder, &mut cmd)
            .map_err(|why| TurnError::new(ErrorKind::Failed, why))?;
    }

    let stop = || req.cancel.load(Ordering::Relaxed);
    let stopped = |answer: String, model_used: String| TurnOutcome {
        answer,
        model_used,
        cancelled: true,
        stop_reason: "cancelled".into(),
        ..Default::default()
    };

    emit(TurnUpdate::Doing(format!("Starting {name}")));
    let talk = Talk::new(
        &req.folder.to_string_lossy(),
        req.eva_version,
        host.supports_forms(),
    );
    let mut pipe = Pipe::start(cmd, talk, true)
        .map_err(|why| TurnError::new(ErrorKind::Failed, format!("{name} did not start: {why}")))?;

    let wanted_model = req
        .model
        .map(str::trim)
        .filter(|m| !matches!(*m, "" | "default"));
    let wanted_effort = req
        .effort
        .map(str::trim)
        .filter(|e| !matches!(*e, "" | "default"));
    // For Antigravity, open first so we can match `<model>-<effort>` or `configOptions`
    // (`model` + `thought_level`) against live offers.
    let defer_model = agent == Agent::Antigravity && (wanted_model.is_some() || wanted_effort.is_some());

    let fail = |pipe: &mut Pipe, why: Failure| -> TurnError {
        pipe.kill();
        if matches!(why, Failure::SignIn(_)) {
            host.note_sign_in(req.bin, SignIn::No);
        }
        error_of(agent, &why)
    };

    let mut prompt_images = false;
    let mut opened = 'open: loop {
        let events = match pipe.until(ANSWERS, &stop) {
            Ok(events) => events,
            Err(halt) => {
                pipe.kill();
                return match halt {
                    Halt::Stopped => Ok(stopped(String::new(), agent.id().into())),
                    Halt::Late => Err(TurnError::new(
                        ErrorKind::Failed,
                        format!("{name} started and then did not answer."),
                    )),
                    Halt::Over => Err(ended_early(agent, &pipe.log())),
                };
            }
        };
        for event in events {
            match event {
                Event::Hello(hello) => {
                    prompt_images = hello.prompt_images;
                    pipe.talk.open(Rules {
                        resume: req.goes_on.map(|(session, _)| session.into()),
                        or_new: true,
                        model: (!defer_model).then_some(wanted_model).flatten().map(Into::into),
                        thought_level: None,
                        modes,
                        load_unasked: false,
                    });
                    if let Err(why) = pipe.send() {
                        pipe.kill();
                        return Err(TurnError::new(ErrorKind::Failed, format!("{name}: {why}")));
                    }
                }
                Event::Opened(opened) => break 'open opened,
                Event::NotOpened(why) => return Err(fail(&mut pipe, why)),
                _ => {}
            }
        }
    };

    // Resolve Antigravity model + effort against live offers, supporting both suffixed IDs
    // (`<model>-<effort>`) and separate `model` + `thought_level` config options.
    if defer_model {
        let (chosen_model, chosen_level) = resolve_agy_choice(&opened, wanted_model, wanted_effort);
        if chosen_model.is_some() || chosen_level.is_some() {
            let events = pipe.talk.work_in_with_level(modes, chosen_model, chosen_level);
            if let Err(why) = pipe.send() {
                pipe.kill();
                return Err(TurnError::new(ErrorKind::Failed, format!("{name}: {why}")));
            }
            let mut settled = None;
            for event in events {
                match event {
                    Event::Opened(at) => settled = Some(at),
                    Event::NotOpened(why) => return Err(fail(&mut pipe, why)),
                    _ => {}
                }
            }
            if settled.is_none() {
                settled = Some('pick: loop {
                    let events = match pipe.until(ANSWERS, &stop) {
                        Ok(events) => events,
                        Err(Halt::Stopped) => {
                            pipe.kill();
                            return Ok(stopped(String::new(), agent.id().into()));
                        }
                        Err(Halt::Late) => {
                            pipe.kill();
                            return Err(TurnError::new(
                                ErrorKind::Failed,
                                format!("{name} started and then did not answer."),
                            ));
                        }
                        Err(Halt::Over) => {
                            pipe.kill();
                            return Err(ended_early(agent, &pipe.log()));
                        }
                    };
                    for event in events {
                        match event {
                            Event::Opened(at) => break 'pick at,
                            Event::NotOpened(why) => return Err(fail(&mut pipe, why)),
                            _ => {}
                        }
                    }
                });
            }
            if let Some(at) = settled {
                opened = at;
            }
        }
    }

    host.note_sign_in(req.bin, SignIn::Yes);
    host.note_models(req.bin, &opened.models);
    let model = opened
        .model
        .as_deref()
        .map_or_else(|| agent.id().to_string(), |m| format!("{}/{m}", agent.id()));
    emit(TurnUpdate::Doing(format!("Answering with {name}")));

    let prompt_text = req
        .goes_on
        .filter(|_| !opened.lost)
        .map_or(req.prompt, |(_, short)| short);
    let mut notices = Vec::new();
    if !req.images.is_empty() {
        if prompt_images {
            let mut blocks: Vec<Value> = req
                .images
                .iter()
                .map(|img| {
                    json!({
                        "type": "image",
                        "data": img.data_base64,
                        "mimeType": img.mime_type,
                    })
                })
                .collect();
            blocks.push(json!({"type": "text", "text": prompt_text}));
            pipe.talk.prompt_blocks(blocks);
        } else {
            let names: Vec<&str> = req.images.iter().map(|i| i.name.as_str()).collect();
            let note = format!(
                "{name} cannot take pictures here, so {} not sent.",
                if names.len() == 1 {
                    format!("{} was", names[0])
                } else {
                    format!("{} were", names.join(", "))
                }
            );
            emit(TurnUpdate::Notice(TurnNotice::new("attachment_skipped", note.clone())));
            notices.push(TurnNotice::new("attachment_skipped", note));
            pipe.talk.prompt(prompt_text);
        }
    } else {
        pipe.talk.prompt(prompt_text);
    }
    if let Err(why) = pipe.send() {
        pipe.kill();
        return Err(TurnError::new(ErrorKind::Failed, format!("{name}: {why}")));
    }

    let mut answer = String::new();
    let mut waiting: VecDeque<Job> = VecDeque::new();
    let mut asking: Option<Asking> = None;
    let mut by_hand: HashSet<String> = HashSet::new();
    let mut new_files: HashMap<String, bool> = HashMap::new();
    let mut usage: Option<Usage> = None;
    let mut alive = Instant::now();
    let mut stopping: Option<Instant> = None;

    let end: Result<String, TurnError> = 'turn: loop {
        if stop() && stopping.is_none() {
            pipe.talk.cancel();
            let _ = pipe.send();
            waiting.clear();
            if let Some(asking) = asking.take() {
                asking.gone.store(true, Ordering::Relaxed);
            }
            stopping = Some(Instant::now());
        }
        if stopping.is_some_and(|at| at.elapsed() > STOPS) {
            break Ok("cancelled".into());
        }
        host.tick();
        emit(TurnUpdate::Tick);
        match asking.as_ref().map(|a| a.answer.try_recv()) {
            None | Some(Err(mpsc::TryRecvError::Empty)) => {}
            Some(reply) => {
                let Some(done) = asking.take() else { continue };
                match (reply, &done.job) {
                    (Ok(Answer::Step(yes, hand)), Job::Step(ask)) => {
                        if hand {
                            by_hand.insert(ask.call.id.clone());
                        }
                        pipe.talk.decide(&ask.key, yes);
                    }
                    (Ok(Answer::Form(filled)), Job::Form(form)) => {
                        pipe.talk.fill(&form.key, filled);
                    }
                    (_, job) => pipe.talk.gone(job.key()),
                }
                let _ = pipe.send();
                alive = Instant::now();
            }
        }
        if asking.is_none() && stopping.is_none() {
            asking = waiting
                .pop_front()
                .map(|job| spawn_job(job, Arc::clone(&host), agent, req.folder, emit));
        }
        match pipe.next(Duration::from_millis(40)) {
            Next::Events(events) => {
                alive = Instant::now();
                for event in events {
                    match event {
                        Event::Ended(why) => break 'turn Ok(why),
                        Event::NotEnded(Failure::SignIn(why)) => {
                            break 'turn Err(fail(&mut pipe, Failure::SignIn(why)));
                        }
                        Event::NotEnded(why) => {
                            pipe.talk.cancel();
                            let _ = pipe.send();
                            break 'turn Err(error_of(agent, &why));
                        }
                        Event::Asks(ask) if !ask.can_allow => {
                            pipe.talk.decide(&ask.key, false);
                            let _ = pipe.send();
                            notices.push(TurnNotice::new(
                                "approval_declined",
                                format!(
                                    "{name} asked for more than this one time, so it did not get a yes: {}",
                                    one_line(&ask.call.title, 200)
                                ),
                            ));
                        }
                        Event::Asks(ask) => waiting.push_back(Job::Step(Box::new(ask))),
                        Event::Form(form) => waiting.push_back(Job::Form(form)),
                        Event::Withdrawn(key) => {
                            waiting.retain(|job| job.key() != key);
                            if asking.as_ref().is_some_and(|a| a.job.key() == key) {
                                if let Some(a) = asking.take() {
                                    a.gone.store(true, Ordering::Relaxed);
                                }
                            }
                        }
                        Event::Usage(said) => {
                            let merged = merge_usage(&mut usage, &said);
                            emit(TurnUpdate::Usage(merged));
                        }
                        other => forward_acp_event(&other, req.folder, &mut answer, &mut by_hand, &mut new_files, emit),
                    }
                }
            }
            Next::Nothing if asking.is_none() && stopping.is_none() && alive.elapsed() > SILENCE => {
                break Err(TurnError::new(
                    ErrorKind::Failed,
                    format!(
                        "{name} said nothing for {} minutes, so Eva stopped it.",
                        SILENCE.as_secs() / 60
                    ),
                ));
            }
            Next::Nothing => {}
            Next::Over => {
                break if stopping.is_some() {
                    Ok("cancelled".into())
                } else {
                    Err(ended_early(agent, &pipe.log()))
                };
            }
        }
    };

    if let Some(asking) = asking.take() {
        asking.gone.store(true, Ordering::Relaxed);
    }
    let why = match end {
        Ok(why) => why,
        Err(err) => {
            pipe.kill();
            return Err(err);
        }
    };

    let until = Instant::now() + LATE_WORDS;
    while let Next::Events(events) = pipe.next(until.saturating_duration_since(Instant::now())) {
        for event in events {
            match event {
                Event::Usage(said) => {
                    let merged = merge_usage(&mut usage, &said);
                    emit(TurnUpdate::Usage(merged));
                }
                Event::Asks(_) | Event::Form(_) => {}
                other => forward_acp_event(&other, req.folder, &mut answer, &mut by_hand, &mut new_files, emit),
            }
        }
    }

    let session = pipe.talk.session().to_string();
    pipe.finish();
    host.tick();
    emit(TurnUpdate::Tick);
    notices.extend(host.drain_notices());
    if let Some(text) = left_off(name, &why) {
        notices.push(TurnNotice::new("agent_stopped", text));
    }
    if !agent.in_plan() {
        if let Some((amount, currency)) = usage
            .as_ref()
            .and_then(|u| u.cost.as_ref())
            .filter(|(amount, _)| *amount > 0.0)
        {
            notices.push(TurnNotice::new(
                "agent_cost",
                format!("{name} says this conversation has cost {} so far.", money(*amount, currency)),
            ));
        }
    }
    Ok(TurnOutcome {
        answer,
        model_used: model,
        session,
        cancelled: stopping.is_some(),
        usage,
        notices,
        rate_limit_events: Vec::new(),
        stop_reason: why,
    })
}

/// Resolve Antigravity model and `thought_level` so that when the user makes no choice, Eva sets
/// the exact default level shown in `/model` (`"medium"` when offered, else the first offered level).
fn resolve_agy_choice(
    opened: &eva_acp::Opened,
    wanted_model: Option<&str>,
    wanted_effort: Option<&str>,
) -> (Option<String>, Option<String>) {
    let default_level = || {
        if opened.thought_levels.iter().any(|l| l.id == "medium") {
            Some("medium".to_string())
        } else {
            eva_router::EFFORT_LEVELS
                .into_iter()
                .find(|lvl| opened.thought_levels.iter().any(|l| l.id == *lvl))
                .map(str::to_string)
        }
    };
    let Some(base) = wanted_model else {
        let level = wanted_effort
            .filter(|e| opened.thought_levels.iter().any(|l| l.id == *e))
            .map(str::to_string);
        return (None, level);
    };
    if let Some(effort) = wanted_effort {
        let suffixed = format!("{base}-{effort}");
        if opened.models.iter().any(|m| m.id == suffixed) {
            return (Some(suffixed), None);
        }
        let level = (!opened.thought_levels.is_empty()).then(|| effort.to_string());
        return (Some(base.to_string()), level);
    }
    if opened.models.iter().any(|m| m.id == base) {
        let level = (!opened.thought_levels.is_empty()).then(default_level).flatten();
        return (Some(base.to_string()), level);
    }
    let medium = format!("{base}-medium");
    if opened.models.iter().any(|m| m.id == medium) {
        return (Some(medium), None);
    }
    let chosen = eva_router::EFFORT_LEVELS
        .into_iter()
        .map(|lvl| format!("{base}-{lvl}"))
        .find(|cand| opened.models.iter().any(|m| m.id == *cand))
        .unwrap_or_else(|| base.to_string());
    (Some(chosen), None)
}

/// Merge incremental ACP `usage_update` (which carries context `used`/`size`) with final
/// `result.usage` (which carries turn token counts without `size`) so neither overwrites the other.
fn merge_usage(acc: &mut Option<Usage>, incoming: &Usage) -> Usage {
    let mut current = acc.clone().unwrap_or_default();
    if incoming.size > 0 {
        current.size = incoming.size;
        current.used = incoming.used;
    } else if incoming.used > 0 && current.size == 0 {
        current.used = incoming.used;
    }
    if incoming.input_tokens > 0
        || incoming.output_tokens > 0
        || incoming.cached_read_tokens > 0
        || incoming.cached_write_tokens > 0
    {
        current.input_tokens = incoming.input_tokens;
        current.output_tokens = incoming.output_tokens;
        current.cached_read_tokens = incoming.cached_read_tokens;
        current.cached_write_tokens = incoming.cached_write_tokens;
    }
    if incoming.cost.is_some() {
        current.cost = incoming.cost.clone();
    }
    *acc = Some(current.clone());
    current
}

fn spawn_job(
    job: Job,
    host: Arc<dyn TurnHost>,
    agent: Agent,
    folder: &Path,
    emit: &mut dyn FnMut(TurnUpdate),
) -> Asking {
    let gone = Arc::new(AtomicBool::new(false));
    let (send, answer) = mpsc::channel();
    match &job {
        Job::Step(ask) => {
            let built = step(ask, folder);
            let gone_worker = Arc::clone(&gone);
            std::thread::spawn(move || {
                let (yes, hand) = host.approve(&built, gone_worker);
                let _ = send.send(Answer::Step(yes, hand));
            });
        }
        Job::Form(form) => {
            if host.supports_forms() {
                emit(TurnUpdate::Doing("Waiting for your answers".into()));
                let form = form.clone();
                let label = agent.label();
                let gone_worker = Arc::clone(&gone);
                std::thread::spawn(move || {
                    let filled = host.ask_form(&form, label, gone_worker);
                    let _ = send.send(Answer::Form(filled));
                });
            } else {
                let _ = send.send(Answer::Form(None));
            }
        }
    }
    Asking { job, gone, answer }
}

fn forward_acp_event(
    event: &Event,
    folder: &Path,
    answer: &mut String,
    by_hand: &mut HashSet<String>,
    new_files: &mut HashMap<String, bool>,
    emit: &mut dyn FnMut(TurnUpdate),
) {
    match event {
        Event::Text(text) => {
            answer.push_str(text);
            emit(TurnUpdate::Text(text.clone()));
        }
        Event::Thought(text) => emit(TurnUpdate::Thought(text.clone())),
        Event::Started(call) => {
            let new_file = acp_file_path(call).is_some_and(|p| is_new_file(&p, folder));
            new_files.insert(call.id.clone(), new_file);
            emit(TurnUpdate::StepStarted {
                id: call.id.clone(),
                tool: name_of(call),
                summary: acp_step_summary(call, folder, new_file),
            });
        }
        Event::Changed(call) => {
            let new_file = *new_files
                .entry(call.id.clone())
                .or_insert_with(|| acp_file_path(call).is_some_and(|p| is_new_file(&p, folder)));
            emit(TurnUpdate::StepChanged {
                id: call.id.clone(),
                tool: name_of(call),
                summary: acp_step_summary(call, folder, new_file),
            });
        }
        Event::Finished(call) => {
            let mut output = String::new();
            words_of(&call.content, &mut output, 4_096);
            if output.is_empty() {
                words_of(&call.output, &mut output, 4_096);
            }
            let new_file = new_files.remove(&call.id).unwrap_or(false);
            emit(TurnUpdate::StepFinished {
                id: call.id.clone(),
                tool: name_of(call),
                summary: acp_step_summary(call, folder, new_file),
                failed: call.failed(),
                output,
                allowed_by_hand: by_hand.remove(&call.id),
            });
        }
        Event::Plan(entries) => emit(TurnUpdate::Plan(entries.clone())),
        _ => {}
    }
}

pub fn title_of(call: &Call) -> String {
    let title = one_line(&call.title, 140);
    if !title.is_empty() {
        return title;
    }
    let wish = eva_acp::Wish::read(call);
    if let Some(cmd) = wish.command {
        return one_line(&cmd, 140);
    }
    if let Some(path) = wish.paths.first() {
        return one_line(path, 140);
    }
    name_of(call).into()
}

pub fn words_of(value: &Value, into: &mut String, limit: usize) {
    if into.len() >= limit {
        return;
    }
    match value {
        Value::String(text) => {
            let text = text.trim();
            if !text.is_empty() {
                if !into.is_empty() {
                    into.push('\n');
                }
                let room = limit.saturating_sub(into.len());
                into.push_str(&text.chars().take(room).collect::<String>());
            }
        }
        Value::Array(all) => {
            for item in all {
                words_of(item, into, limit);
            }
        }
        Value::Object(map) => {
            for key in ["text", "content", "output", "stdout", "stderr", "message"] {
                if let Some(field) = map.get(key) {
                    words_of(field, into, limit);
                }
            }
        }
        _ => {}
    }
}

fn error_of(agent: Agent, why: &Failure) -> TurnError {
    match why {
        Failure::SignIn(_) => TurnError::new(ErrorKind::SignIn, sentence(agent, why)),
        Failure::Model(_) => TurnError::new(ErrorKind::Model, sentence(agent, why)),
        Failure::Unasked(_) => TurnError::new(ErrorKind::Unasked, sentence(agent, why)),
        Failure::Said(said) if is_sign_in_error(agent, said) => {
            TurnError::new(ErrorKind::SignIn, signed_out(agent))
        }
        Failure::Said(said) if is_plan_limit(said) => TurnError::new(
            ErrorKind::PlanLimit,
            format!("Your {} plan limit is reached: {}", agent.label(), one_line(said, 300)),
        ),
        Failure::Said(_) => TurnError::new(ErrorKind::Failed, sentence(agent, why)),
    }
}

fn ended_early(agent: Agent, log: &str) -> TurnError {
    let name = agent.label();
    let log = one_line(log, 300);
    if !log.is_empty() && is_sign_in_error(agent, &log) {
        return TurnError::new(ErrorKind::SignIn, signed_out(agent));
    }
    if !log.is_empty() && is_plan_limit(&log) {
        return TurnError::new(
            ErrorKind::PlanLimit,
            format!("Your {name} plan limit is reached: {log}"),
        );
    }
    let msg = if log.is_empty() {
        format!("{name} ended before its answer was complete.")
    } else {
        format!("{name} ended before its answer was complete: {log}")
    };
    TurnError::new(ErrorKind::Failed, msg)
}

/// Why an answer ends where it does, when that is not its real end.
pub fn left_off(name: &str, why: &str) -> Option<String> {
    Some(match why {
        "refusal" => format!("{name} did not want to answer this."),
        "max_tokens" => {
            format!("{name} reached the longest answer it can give. Write \"go on\" for the rest.")
        }
        "max_turn_requests" => {
            format!("{name} reached the most steps it takes for one message. Write \"go on\" for the rest.")
        }
        _ => return None,
    })
}

pub fn money(amount: f64, currency: &str) -> String {
    let digits = if amount < 1.0 { 4 } else { 2 };
    format!("{amount:.digits$} {}", if currency.is_empty() { "USD" } else { currency })
}

/// How much of the prior messages [`handoff_summary`] would include.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HandoffReach {
    None,
    Whole,
    Partial,
}

/// Cut the middle of a long message so both its beginning and its conclusion survive handover.
fn clip_middle(text: &str, most: usize) -> (String, bool) {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= most {
        return (line, false);
    }
    if most <= 5 {
        return (chars.into_iter().take(most).collect(), true);
    }
    let keep = most - 3;
    let head = keep / 2;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - (keep - head)..].iter().collect();
    (format!("{start} … {end}"), true)
}

fn handoff_parts(prior: &[(bool, String)]) -> Option<(Vec<String>, usize, bool)> {
    const MAX_TURNS: usize = 8;
    const MAX_PER_TURN: usize = 600;
    const MAX_TOTAL: usize = 3_200;

    let non_empty: Vec<(bool, &str)> = prior
        .iter()
        .filter_map(|(is_user, text)| (!text.trim().is_empty()).then_some((*is_user, text.trim())))
        .collect();
    if non_empty.is_empty() {
        return None;
    }

    let mut kept_rev: Vec<String> = Vec::new();
    let (mut total, mut clipped) = (0usize, false);
    for &(is_user, text) in non_empty.iter().rev().take(MAX_TURNS) {
        let role = if is_user { "User" } else { "Assistant" };
        let (body, mut line_clipped) = clip_middle(text, MAX_PER_TURN);
        let mut line = format!("{role}: {body}");
        if kept_rev.is_empty() && line.len() > MAX_TOTAL {
            let (shortened, more) = clip_middle(&line, MAX_TOTAL);
            line = shortened;
            line_clipped |= more;
        }
        if !kept_rev.is_empty() && total + line.len() > MAX_TOTAL {
            break;
        }
        total += line.len();
        clipped |= line_clipped;
        kept_rev.push(line);
    }
    if kept_rev.is_empty() {
        return None;
    }
    kept_rev.reverse();
    let omitted = non_empty.len().saturating_sub(kept_rev.len());
    Some((kept_rev, omitted, clipped))
}

/// Inspect how much of `prior` [`handoff_summary`] will send, using the exact same limits.
pub fn handoff_reach(prior: &[(bool, String)]) -> HandoffReach {
    match handoff_parts(prior) {
        None => HandoffReach::None,
        Some((_, omitted, clipped)) if omitted > 0 || clipped => HandoffReach::Partial,
        Some(_) => HandoffReach::Whole,
    }
}

/// Build a concise handover summary of prior conversation turns when switching from another model
/// or program mid-chat. Keeps the newest messages within the character budget and cuts the middle
/// of long messages.
pub fn handoff_summary(prior: &[(bool, String)], next_message: &str) -> String {
    let Some((kept, omitted, _)) = handoff_parts(prior) else {
        return next_message.to_string();
    };
    let mut lines = Vec::with_capacity(kept.len() + usize::from(omitted > 0));
    if omitted > 0 {
        lines.push(format!("({omitted} earlier message{} omitted)", if omitted == 1 { "" } else { "s" }));
    }
    lines.extend(kept);
    format!(
        "[Conversation so far — handed over from the previous model]\n{}\n\n[New message]\n{}",
        lines.join("\n"),
        next_message
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handoff_reach_matches_empty_whole_and_partial_handovers() {
        assert_eq!(handoff_reach(&[]), HandoffReach::None);
        assert_eq!(handoff_reach(&[(true, "   \n\t ".into())]), HandoffReach::None);

        let short = vec![
            (true, "First question".into()),
            (false, "First answer".into()),
        ];
        assert_eq!(handoff_reach(&short), HandoffReach::Whole);

        let clipped = vec![(true, "a".repeat(650))];
        assert_eq!(handoff_reach(&clipped), HandoffReach::Partial);

        let many: Vec<(bool, String)> = (0..10)
            .map(|i| (i % 2 == 0, format!("turn {i}")))
            .collect();
        assert_eq!(handoff_reach(&many), HandoffReach::Partial);

        // Within 8 messages, but exceeding the 3,200-byte total budget omits earlier messages.
        let over_budget: Vec<(bool, String)> = (0..7)
            .map(|i| (i % 2 == 0, "x".repeat(550)))
            .collect();
        assert_eq!(handoff_reach(&over_budget), HandoffReach::Partial);
    }
}
