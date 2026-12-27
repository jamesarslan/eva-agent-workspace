//! Agents that stay open and speak the Agent Client Protocol: FreeHand, and the programs of
//! [`crate::acp_agents`]. One driver for all of them. FreeHand asks nothing and has a saved account
//! that is checked again before each message; the others ask before a step, and the mode of the
//! session or the person answers.
use super::*;
use crate::acp_agents::{self, heard::words_of, Step};
use crate::agent_profiles::host;
use eva_acp::{Call, Event, Failure, Form, Modes, Permission, Program, Rules, Talk, WishKind};
use eva_judge::Looked;
use std::future::Future;

/// How long FreeHand may take for each step of its start.
const FREEHAND_ANSWERS: Duration = Duration::from_secs(20);
/// How long an agent may take to stop its turn before Eva ends it.
const STOPS: Duration = Duration::from_secs(10);
/// How long it may take to put its things away at the end.
const TIDY_UP: Duration = Duration::from_secs(1);
/// The most text kept from one result. The agent itself always has all of it.
const RESULT_CHARS: usize = 12_000;
const NO_LOOKING: &str = "has no way of working that only reads. Choose another access for this session, or another agent.";

/// What the person, or the mode of the session, answered to the agent.
pub(super) enum Reply {
    Step { request: String, yes: bool },
    Form { request: String, answers: Option<Map<String, Value>> },
}

/// The way back to the agent, for an answer that comes from a page or a command.
#[derive(Default)]
pub(super) struct Side(StdMutex<Option<mpsc::UnboundedSender<Reply>>>);

impl LiveWorkSession {
    pub(super) fn answer_agent(&self, reply: Reply) -> Result<(), String> {
        if !matches!(self.harness, HarnessKind::Acp(_)) { return Ok(()); }
        let side = self.acp.0.lock().unwrap_or_else(|p| p.into_inner());
        side.as_ref().and_then(|side| side.send(reply).ok()).ok_or_else(|| format!("{} does not run any more.", self.harness.label()))
    }

    /// The way of working that fits the access of the session.
    fn way(&self, program: Program) -> Result<Modes, String> {
        let level = eva_worklevel::current_level(&self.db.data_dir());
        if self.trust_mode().clamped_to(level) != TrustMode::Strict { return Ok(program.asks()); }
        program.looks().ok_or_else(|| format!("{} {NO_LOOKING}", program.label()))
    }

    fn wanted_model(&self) -> Option<String> { Some(self.choice().agent_model).filter(|model| !matches!(model.trim(), "" | "default")) }
}

/// The program and the conversation with it.
struct Wire {
    child: tokio::process::Child,
    stdin: Option<tokio::process::ChildStdin>,
    frames: mpsc::UnboundedReceiver<Value>,
    talk: Talk,
    /// Set while the program has a process group of its own that was not ended yet.
    group: Option<u32>,
}

impl Drop for Wire {
    fn drop(&mut self) {
        if let Some(pid) = self.group.take() { acp_agents::end_tree(pid); }
    }
}

impl Wire {
    fn start(cmd: std::process::Command, talk: Talk, group: bool) -> Result<(Self, StderrTail), String> {
        let mut cmd = TokioCommand::from(cmd);
        // A failed start must not leave the agent running.
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let tail = spawn_stderr_tail(child.stderr.take());
        let (send, frames) = mpsc::unbounded_channel();
        // Read on its own: a wait for a line that is given up in the middle would lose its beginning.
        if let Some(out) = child.stdout.take() {
            tokio::spawn(async move {
                let mut lines = BufReader::new(out).split(b'\n');
                while let Ok(Some(line)) = lines.next_segment().await {
                    let Ok(frame) = serde_json::from_slice::<Value>(&line) else { continue };
                    if send.send(frame).is_err() { return; }
                }
            });
        }
        let group = child.id().filter(|_| group);
        Ok((Self { stdin: child.stdin.take(), child, frames, talk, group }, tail))
    }

    async fn send(&mut self) -> Result<(), String> {
        Self::write_frames(&mut self.stdin, self.talk.take_out()).await
    }

    async fn write_frames(stdin: &mut Option<tokio::process::ChildStdin>, frames: Vec<Value>) -> Result<(), String> {
        for frame in frames {
            let stdin = stdin.as_mut().ok_or("it closed its input")?;
            stdin.write_all(format!("{frame}\n").as_bytes()).await.map_err(|e| e.to_string())?;
            stdin.flush().await.map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// End the conversation, and then all of the program.
    async fn finish(&mut self, politely: bool) -> Option<std::process::ExitStatus> {
        if politely && self.talk.close() && self.send().await.is_ok() {
            let _ = tokio::time::timeout(TIDY_UP, self.frames.recv()).await;
        }
        self.stdin = None;
        let mut status = if politely { tokio::time::timeout(TIDY_UP, self.child.wait()).await.ok().and_then(Result::ok) } else { None };
        if let Some(pid) = self.group.take() { let _ = tokio::task::spawn_blocking(move || acp_agents::end_tree(pid)).await; }
        if status.is_none() {
            let _ = self.child.kill().await;
            status = self.child.wait().await.ok();
        }
        status
    }
}

type StderrTail = (Arc<StdMutex<VecDeque<String>>>, Option<tokio::task::JoinHandle<()>>);

/// A step that was looked at, beside the turn.
pub(super) struct Judged {
    token: u64,
    ask: Box<Permission>,
    step: Step,
    /// Exact unredacted detail verified for `WorkGrant` evaluation and decision-time re-verification.
    /// Kept only in memory; `None` when the step is partial, unclear, or ineligible for repeat grants.
    grant_detail: Option<String>,
    mode: eva_approvals::Mode,
    rules: eva_approvals::Step,
    looked: Option<Looked>,
}

/// The questions of the agent that wait on the page, by the number they have there.
#[derive(Default)]
struct Open(HashMap<String, (String, Option<Form>)>);

/// In-flight permission judgements by ACP request key, so withdrawn or superseded results are dropped.
#[derive(Default)]
struct Looks {
    next: u64,
    active: HashMap<String, u64>,
}

impl Looks {
    fn register(&mut self, key: &str) -> u64 {
        self.next = self.next.wrapping_add(1);
        self.active.insert(key.to_string(), self.next);
        self.next
    }

    fn take(&mut self, key: &str, token: u64) -> bool {
        if self.active.get(key) != Some(&token) {
            return false;
        }
        self.active.remove(key);
        true
    }

    fn remove(&mut self, key: &str) { self.active.remove(key); }
    fn clear(&mut self) { self.active.clear(); }
}

impl WorkSessionManager {
    pub(super) async fn start_acp_driver(
        self: &Arc<Self>,
        live: &Arc<LiveWorkSession>,
        bin: PathBuf,
        resume: Option<&str>,
        selected: Option<vendor::Lease>,
    ) -> Result<(), String> {
        let program = match live.harness { HarnessKind::Acp(program) => Some(program), _ => None };
        let pinned = program.is_none() && !live.model_connection.is_empty();
        let level = self.current_work_level();
        let resume = resume.filter(|id| !id.trim().is_empty());
        let folder = live.cwd.to_string_lossy().into_owned();
        let mut native_home = None;
        let mut rules = Rules { resume: resume.map(str::to_string), load_unasked: true, or_new: !pinned, ..Rules::default() };
        let cmd = match program {
            Some(program) => {
                if live.sandbox_enabled {
                    return Err(format!("This project requires a sandbox, and {} cannot run in one yet. Choose another agent.", program.label()));
                }
                if !live.model_connection.is_empty() {
                    return Err(format!("{} uses its own sign-in. Choose it without a saved connection.", program.label()));
                }
                (rules.load_unasked, rules.modes, rules.model) = (false, live.way(program)?, live.wanted_model());
                let mut cmd = acp_agents::command(program, &bin, &live.cwd);
                cmd.env("EVA_WORK_LEVEL", level.as_str());
                if let Some(found) = acp_agents::without_folder(&self.db.data_dir(), program, &live.cwd, &mut cmd)? { live.say_left_out(&found); }
                cmd
            }
            None => {
                let mut cmd = vendor::command(live, &bin, &["acp".to_string()], level, selected.as_ref())?;
                if selected.is_some() {
                    let home = cmd.get_envs().find(|(k, _)| *k == "FREEHAND_HOME").and_then(|(_, v)| v).map(PathBuf::from).ok_or(vendor::CHANGED)?;
                    if let Some(sid) = resume { verify_freehand_route(&home, &live.cwd, sid)?; }
                    native_home = Some(home);
                }
                if let Some(b) = live.bridge.get() {
                    model_connections::freehand::prepare(&mut cmd, &b.home, &b.base, b.model(), &live.cwd, resume)?;
                }
                cmd
            }
        };
        let name = live.harness.label();
        let (mut wire, (stderr_tail, stderr_task)) = Wire::start(cmd, Talk::new(&folder, crate::VERSION, program.is_some()), program.is_some())
            .map_err(|e| format!("{name} did not start: {e}"))?;
        wire.send().await?;
        let mut greeted = false;
        let opened = 'open: loop {
            let limit = if program.is_some() { acp_agents::ANSWERS } else { FREEHAND_ANSWERS };
            let frame = tokio::time::timeout(limit, wire.frames.recv()).await.map_err(|_| format!("{name} started and then did not answer."))?;
            let Some(frame) = frame else {
                let status = wire.finish(false).await;
                if let Some(task) = stderr_task { let _ = tokio::time::timeout(Duration::from_millis(500), task).await; }
                return Err(describe_exit(name, status, &stderr_lines(&stderr_tail, 5)));
            };
            // A pinned conversation goes on only when FreeHand says exactly what was asked for.
            if pinned && frame.get("method").is_none() {
                let said = &frame["result"];
                if !greeted {
                    if frame["jsonrpc"] != "2.0" || frame.get("error").is_some() || said["protocolVersion"] != 1 || said["agentInfo"]["name"] != "freehand" {
                        return Err("FreeHand could not confirm the ACP session.".into());
                    }
                    if live.bridge.get().is_some() { model_connections::freehand::check_version(&said["agentInfo"]["version"])?; }
                } else if resume.is_some_and(|old| !model_connections::freehand::loaded(&frame, old)) {
                    return Err("FreeHand could not reopen this conversation. No prompt was sent.".into());
                } else if frame.get("error").is_some() || frame["jsonrpc"] != "2.0" {
                    return Err("FreeHand could not start this private conversation. No prompt was sent.".into());
                }
            }
            for event in wire.talk.take(&frame) {
                match event {
                    Event::Hello(_) => {
                        greeted = true;
                        wire.talk.open(rules.clone());
                    }
                    Event::Opened(opened) => break 'open opened,
                    Event::NotOpened(why) => return Err(why_not(program, &bin, &why)),
                    _ => {}
                }
            }
            wire.send().await?;
        };
        let conversation = opened.session.clone();
        if let Some(b) = live.bridge.get() {
            model_connections::freehand::verify(&b.home, &b.base, b.model(), &live.cwd, &conversation)?;
        }
        if let Some(home) = native_home {
            verify_freehand_route(&home, &live.cwd, &conversation)?;
            live.vendor.freehand.set((home, conversation.clone())).map_err(|_| vendor::CHANGED)?;
        }
        live.set_harness_session_id(conversation.clone());
        if program.is_some() {
            host::note(&bin, host::SignIn::Yes);
            host::remember(&bin, &opened.models);
            live.note_model(opened.model.as_deref().unwrap_or_default(), "");
        }
        if opened.lost {
            live.append_event("status", json!({
                "state": "context_lost",
                "text": format!("{name} could not reopen the earlier conversation, so it starts fresh."),
            }));
        }

        let wake = Arc::new(Notify::new());
        let (interrupt_tx, interrupt_rx) = mpsc::unbounded_channel::<()>();
        let (stop_tx, stop_rx) = mpsc::unbounded_channel::<()>();
        let (reply_tx, replies) = mpsc::unbounded_channel();
        {
            let mut driver = live.driver.lock().await;
            if !live.is_live() { return Err(format!("This session ended before {name} was ready.")); }
            *live.acp.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(reply_tx);
            *driver = Some(DriverControl::Queued { wake: Arc::clone(&wake), interrupt_tx, stop_tx });
        }
        let (judged_tx, judged) = mpsc::unbounded_channel();
        let driver = Driver {
            mgr: Arc::clone(self), live: Arc::clone(live), program, bin, selected, pinned, conversation,
            wire, wake, interrupt: interrupt_rx, stop: stop_rx, replies, judged, judged_tx,
            open: Open::default(), looks: Looks::default(), begun: HashSet::new(),
        };
        tokio::spawn(driver.run(stderr_tail, stderr_task));
        Ok(())
    }
}

/// Why an agent could not begin, in words for the person.
fn why_not(program: Option<Program>, bin: &Path, why: &Failure) -> String {
    match (program, why) {
        (Some(program), why) => {
            if matches!(why, Failure::SignIn(_)) { host::note(bin, host::SignIn::No); }
            acp_agents::sentence(program, why)
        }
        (None, Failure::SignIn(said) | Failure::Said(said)) => said.clone(),
        (None, _) => "FreeHand could not start the conversation.".into(),
    }
}

/// How a turn, or the whole session, ended.
enum End {
    /// The turn is over and the session waits for the next message.
    Turn,
    /// The person ended the session.
    Stopped,
    Failed(String),
}

struct Driver {
    mgr: Arc<WorkSessionManager>,
    live: Arc<LiveWorkSession>,
    /// `None` for FreeHand.
    program: Option<Program>,
    bin: PathBuf,
    selected: Option<vendor::Lease>,
    pinned: bool,
    conversation: String,
    wire: Wire,
    wake: Arc<Notify>,
    interrupt: mpsc::UnboundedReceiver<()>,
    stop: mpsc::UnboundedReceiver<()>,
    replies: mpsc::UnboundedReceiver<Reply>,
    judged: mpsc::UnboundedReceiver<Judged>,
    judged_tx: mpsc::UnboundedSender<Judged>,
    open: Open,
    looks: Looks,
    /// The steps of this turn that the page shows.
    begun: HashSet<String>,
}

impl Driver {
    async fn run(mut self, stderr_tail: Arc<StdMutex<VecDeque<String>>>, stderr_task: Option<tokio::task::JoinHandle<()>>) {
        let name = self.live.harness.label();
        let _process = self.live.process.track(crate::watch::WorkProcess::capture(&self.wire.child));
        let failure = loop {
            let Some(queued) = self.live.next_queued(&mut self.interrupt) else {
                tokio::select! {
                    _ = self.wake.notified() => continue,
                    _ = self.stop.recv() => break None,
                    frame = self.wire.frames.recv() => match frame {
                        Some(frame) => { self.between(frame).await; continue }
                        None => break Some(if self.selected.is_some() { vendor::FAILED.to_string() } else { String::new() }),
                    },
                }
            };
            self.live.emit_queue_update();
            self.live.set_status("running", None);
            self.live.append_event("status", json!({"state": "running", "text": format!("Running {}", if self.program.is_some() { name } else { "FreeHand ACP turn" })}));
            let end = match self.before().await {
                Ok(true) => self.turn(&queued.message).await,
                Ok(false) => End::Turn,
                Err(end) => end,
            };
            self.close_open();
            match end {
                End::Turn => self.live.set_status("idle", None),
                End::Stopped => break None,
                End::Failed(why) => break Some(why),
            }
        };
        if let Some(b) = self.live.bridge.get() { b.close(); }
        *self.live.acp.0.lock().unwrap_or_else(|p| p.into_inner()) = None;
        self.close_open();
        // An agent that broke down gets a moment to write why, and one that was stopped to tidy up.
        let politely = if self.program.is_some() { failure.is_none() } else { failure.is_some() && self.selected.is_none() };
        let status = self.wire.finish(politely).await;
        if let Some(task) = stderr_task { let _ = tokio::time::timeout(Duration::from_millis(500), task).await; }
        // Without a reason Eva stopped it: `end_session` already marked it ended, and a daemon stop
        // leaves the stored status for boot recovery (`interrupted`).
        let Some(why) = failure.filter(|_| self.live.status() != "ended") else { return };
        let code = status.and_then(|status| status.code());
        if self.pinned || self.program.is_some() && !why.is_empty() {
            self.mgr.handle_harness_exit(&self.live, &why, code, &[]).await;
        } else {
            let lines = stderr_lines(&stderr_tail, 5);
            self.mgr.handle_harness_exit(&self.live, &describe_exit(name, status, &lines), code, &lines).await;
        }
    }

    /// What has to be right before a message goes out. False when the turn ends without one.
    async fn before(&mut self) -> Result<bool, End> {
        let live = Arc::clone(&self.live);
        if let Some(b) = live.bridge.get() {
            let ticket = b.ticket();
            let checked = async {
                model_connections::compatible(live.harness, &live.preset, live.advisor, live.sandbox_enabled, live.trust_mode(), self.mgr.current_work_level())?;
                b.check_for(ticket).await?;
                model_connections::freehand::verify(&b.home, &b.base, b.model(), &live.cwd, &self.conversation)?;
                b.enable_for(ticket)?;
                Ok::<(), String>(())
            }.await;
            if self.stop.try_recv().is_ok() || !live.is_live() {
                b.close();
                return Err(End::Stopped);
            }
            if !b.current(ticket) || self.interrupt.try_recv().is_ok() {
                b.disable();
                live.append_event("turn_end", json!({"status": "cancelled"}));
                return Ok(false);
            }
            if let Err(why) = checked {
                b.close();
                return Err(End::Failed(why));
            }
        }
        if let Some(account) = &self.selected {
            match vendor::dispatch(&live, account, &mut self.stop, &mut self.interrupt).await {
                vendor::Dispatch::Ready => {}
                vendor::Dispatch::Stopped => return Err(End::Stopped),
                vendor::Dispatch::Cancelled => return Ok(false),
                vendor::Dispatch::Failed(why) => return Err(End::Failed(why.into())),
            }
        }
        let Some(program) = self.program else { return Ok(true) };
        // The access or the model may be another one since the last message.
        let modes = match live.way(program) {
            Ok(modes) => modes,
            Err(why) => { self.failed_turn(&why); return Ok(false); }
        };
        let mut events = self.wire.talk.work_in(modes, live.wanted_model());
        let until = tokio::time::Instant::now() + acp_agents::ANSWERS;
        loop {
            for event in events {
                match event {
                    Event::Opened(opened) => {
                        live.note_model(opened.model.as_deref().unwrap_or_default(), "");
                        return Ok(true);
                    }
                    Event::NotOpened(why) => {
                        self.failed_turn(&why_not(Some(program), &self.bin, &why));
                        return Ok(false);
                    }
                    _ => {}
                }
            }
            if let Err(why) = self.wire.send().await { return Err(End::Failed(format!("{} does not answer: {why}", program.label()))); }
            tokio::select! {
                _ = self.stop.recv() => return Err(End::Stopped),
                frame = tokio::time::timeout_at(until, self.wire.frames.recv()) => match frame {
                    Ok(Some(frame)) => events = self.wire.talk.take(&frame),
                    Ok(None) => return Err(End::Failed(String::new())),
                    Err(_) => return Err(End::Failed(format!("{} does not answer.", program.label()))),
                },
            }
        }
    }

    fn failed_turn(&self, why: &str) {
        self.live.append_event("error", json!({"message": why}));
        self.live.append_event("turn_end", json!({"status": "error"}));
    }

    async fn turn(&mut self, message: &str) -> End {
        let name = self.live.harness.label();
        self.begun.clear();
        let request = self.wire.talk.prompt(message);
        if let Err(why) = self.wire.send().await {
            return End::Failed(if self.selected.is_some() { vendor::FAILED.into() } else { format!("{name} stopped accepting messages: {why}") });
        }
        let mut stopping: Option<tokio::time::Instant> = None;
        loop {
            let late = async { match stopping { Some(until) => tokio::time::sleep_until(until).await, None => std::future::pending().await } };
            tokio::select! {
                frame = self.wire.frames.recv() => {
                    let Some(mut frame) = frame else {
                        return End::Failed(if self.selected.is_some() { vendor::FAILED.into() } else { String::new() });
                    };
                    if self.selected.is_some() && !vendor::acp_update(&frame, &self.conversation, request) { return End::Failed(vendor::FAILED.into()); }
                    if let Some(b) = self.live.bridge.get() {
                        if let Some(why) = b.reason() { b.disable(); return End::Failed(why.to_owned()); }
                        if !model_connections::freehand::check_update(&mut frame, &b.base, &self.conversation) {
                            b.disable();
                            return End::Failed("FreeHand could not confirm this conversation. Resume to try again.".into());
                        }
                    }
                    let events = self.wire.talk.take(&frame);
                    // Also what the conversation answers by itself, such as a request that Eva does not serve.
                    let _ = self.wire.send().await;
                    for event in events {
                        // Some send their last words and their numbers after the end.
                        if self.program.is_some() && matches!(event, Event::Ended(_)) {
                            let until = tokio::time::Instant::now() + acp_agents::LATE_WORDS;
                            while let Ok(Some(frame)) = tokio::time::timeout_at(until, self.wire.frames.recv()).await { self.between(frame).await; }
                        }
                        if let Some(end) = self.take(event).await {
                            if let Some(b) = self.live.bridge.get() {
                                b.disable();
                                if let Some(why) = b.reason() { return End::Failed(why.to_string()); }
                            }
                            return end;
                        }
                    }
                }
                Some(judged) = self.judged.recv() => self.settle(judged).await,
                Some(reply) = self.replies.recv() => self.pass_on(reply).await,
                Some(()) = self.interrupt.recv() => {
                    self.wire.talk.cancel();
                    let _ = self.wire.send().await;
                    self.close_open();
                    if self.program.is_some() { stopping = Some(tokio::time::Instant::now() + STOPS); }
                }
                Some(()) = self.stop.recv() => {
                    if self.program.is_some() {
                        self.wire.talk.cancel();
                        let _ = self.wire.send().await;
                    }
                    return End::Stopped;
                }
                () = late => {
                    self.live.append_event("turn_end", json!({"status": "cancelled"}));
                    return End::Failed(format!("{name} did not stop, so Eva ended it. Your next message starts it again."));
                }
            }
        }
    }

    /// A frame while no turn runs.
    async fn between(&mut self, mut frame: Value) {
        if let Some(b) = self.live.bridge.get() {
            if !model_connections::freehand::check_update(&mut frame, &b.base, &self.conversation) { return; }
        }
        let events = self.wire.talk.take(&frame);
        let _ = self.wire.send().await;
        for event in events {
            if !matches!(event, Event::Ended(_) | Event::NotEnded(_)) { self.take(event).await; }
        }
    }

    /// One thing that the agent said. Returns how the turn ended, when it did.
    async fn take(&mut self, event: Event) -> Option<End> {
        let live = &self.live;
        match event {
            Event::Text(text) => { live.append_event("text_delta", json!({"delta": text})); }
            Event::Thought(text) => { live.append_event("thinking_delta", json!({"delta": text})); }
            Event::Started(call) => if !self.is_only_coming(&call) { self.begin(&call); },
            Event::Changed(call) => {
                if !self.is_only_coming(&call) { self.begin(&call); }
                let empty = call.content.is_null() || call.content.as_array().is_some_and(Vec::is_empty);
                if self.begun.contains(&call.id) && !(empty && self.program.is_some()) {
                    self.live.append_event("tool_update", json!({"tool_call_id": call.id, "partial_result": call.content}));
                }
            }
            Event::Finished(call) => {
                self.begin(&call);
                let live = &self.live;
                let result = if self.program.is_some() { result_of(&call) } else { call.content.clone() };
                live.append_event("tool_end", json!({"tool_call_id": call.id, "tool_name": self.name_of(&call), "result": result, "is_error": call.failed()}));
            }
            Event::Plan(steps) => {
                let items: Vec<Value> = steps.into_iter().map(|(content, status)| json!({"content": content, "status": status})).collect();
                if let Ok(mut inner) = live.inner.lock() { inner.todos = items.clone(); }
                live.append_event("todo_update", json!({"items": items}));
            }
            Event::Usage(usage) => live.note_agent_usage(&usage),
            Event::Asks(ask) => {
                self.begin(&ask.call);
                self.look_at(ask).await;
            }
            Event::Form(form) => self.put(form),
            Event::Withdrawn(key) => {
                self.looks.remove(&key);
                let gone: Vec<String> = self.open.0.iter().filter(|(_, (open, _))| *open == key).map(|(request, _)| request.clone()).collect();
                self.take_back(gone);
            }
            Event::Ended(why) => {
                if let Some(text) = acp_agents::chat::left_off(live.harness.label(), &why).filter(|_| self.program.is_some()) {
                    live.append_event("status", json!({"state": "warn", "text": text}));
                }
                live.append_event("turn_end", json!({"status": why}));
                return Some(End::Turn);
            }
            Event::NotEnded(why) => {
                // It works without asking now, and only its own program could change that.
                let ends = self.program.is_some() && matches!(why, Failure::Unasked(_));
                let text = match live.bridge.get() {
                    Some(_) => "FreeHand could not complete this turn. Check the account in Models.".to_string(),
                    None => why_not(self.program, &self.bin, &why),
                };
                self.failed_turn(&text);
                return Some(if ends { End::Failed(text) } else { End::Turn });
            }
            Event::Hello(_) | Event::Opened(_) | Event::NotOpened(_) => {}
        }
        None
    }

    /// Some agents tell of a step before they know what it is, and say its command only later.
    fn is_only_coming(&self, call: &Call) -> bool { self.program.is_some() && matches!(call.status.as_str(), "" | "pending") }

    /// Show a step once.
    fn begin(&mut self, call: &Call) {
        if !self.begun.insert(call.id.clone()) { return; }
        let args = if call.input.is_null() && self.program.is_some() { json!({"description": acp_agents::heard::title_of(call)}) } else { call.input.clone() };
        self.live.append_event("tool_start", json!({"tool_call_id": call.id, "tool_name": self.name_of(call), "args": args}));
    }

    /// FreeHand's titles were the names of its steps from the start, and pages show them so.
    fn name_of(&self, call: &Call) -> String {
        match self.program {
            Some(_) => acp_agents::name_of(call).into(),
            None if call.title.is_empty() => "tool".into(),
            None => call.title.clone(),
        }
    }

    /// Judge a step beside the turn, because the second look can take seconds.
    async fn look_at(&mut self, ask: Permission) {
        if self.program.is_none() || !ask.can_allow {
            self.wire.talk.decide(&ask.key, false);
            let _ = self.wire.send().await;
            let text = if self.program.is_none() { "FreeHand asked for a step that Eva cannot answer, so it did not get a yes.".to_string() }
                else { format!("{} asked for more than this one time, so it did not get a yes: {}", self.live.harness.label(), acp_agents::one_line(&ask.call.title, 200)) };
            self.live.append_event("status", json!({"state": "warn", "text": text}));
            return;
        }
        let token = self.looks.register(&ask.key);
        let (live, send) = (Arc::clone(&self.live), self.judged_tx.clone());
        tokio::task::spawn_blocking(move || {
            let _ = send.send(judge_permission(&live, token, ask));
        });
    }

    async fn settle(&mut self, judged: Judged) {
        let stdin = &mut self.wire.stdin;
        settle_judged(
            &self.live,
            &mut self.wire.talk,
            &mut self.open,
            &mut self.looks,
            judged,
            |frames| Wire::write_frames(stdin, frames),
        )
        .await;
    }

    /// Put a question with fields on the page.
    fn put(&mut self, form: Form) {
        let request = format!("acp_{}", Uuid::new_v4().simple());
        let fields = form.fields.iter().map(|field| FormField {
            name: field.name.clone(),
            label: field.label.clone(),
            kind: field.kind.into(),
            options: field.options.iter().map(|(value, label)| crate::omp_rpc::FormOption { value: value.clone(), label: label.clone() }).collect(),
            value: field.value.clone(),
            required: field.required,
        }).collect();
        let question = PendingQuestion {
            request_id: request.clone(),
            method: "form".into(),
            title: Some(format!("{} asks", self.live.harness.label())),
            text: if form.message.trim().is_empty() { crate::omp_rpc::QUESTION_FALLBACK_TEXT.into() } else { form.message.clone() },
            fields: Some(fields),
            created_at: now_iso(),
            ..PendingQuestion::default()
        };
        let event = json!(question);
        self.open.0.insert(request, (form.key.clone(), Some(form)));
        if let Ok(mut inner) = self.live.inner.lock() { inner.pending_questions.push(question); }
        self.live.set_status("needs_you", None);
        self.live.append_event("question", event);
    }

    async fn pass_on(&mut self, reply: Reply) {
        apply_reply(&mut self.wire.talk, &mut self.open, reply);
        let _ = self.wire.send().await;
    }

    /// No question outlives its turn.
    fn close_open(&mut self) {
        self.looks.clear();
        let all = self.open.0.keys().cloned().collect();
        self.take_back(all);
    }

    fn take_back(&mut self, requests: Vec<String>) {
        take_back_requests(&self.live, &mut self.open, requests);
    }
}

/// Exact unredacted detail eligible for `WorkGrant` evaluation and decision-time re-verification,
/// or `None` when the step is partial, unclear, truncated, or otherwise ineligible.
fn exact_grant_detail(ask: &Permission, step: &Step) -> Option<String> {
    if !ask.wish.clear || step.subject.unclear.is_some() || !step.also.is_empty() {
        return None;
    }
    let detail = match ask.wish.kind {
        WishKind::Run | WishKind::Look => step.detail.clone(),
        WishKind::Change => {
            return step.exact_write().map(|(path, content)| format!("Path: {path}\nContent:\n{content}"));
        }
        WishKind::Delete | WishKind::Move | WishKind::Other => return None,
    };
    if eva_approvals::leaves_out(step.tool, &detail) {
        return None;
    }
    let parsed = crate::work_policy::parse_approval_detail(step.tool, &detail);
    if parsed.unclear.is_some() {
        return None;
    }
    if step.tool == "bash" && (step.command.is_none() || step.command.as_deref() != parsed.command.as_deref()) {
        return None;
    }
    Some(detail)
}

fn judge_permission(live: &LiveWorkSession, token: u64, ask: Permission) -> Judged {
    let step = acp_agents::step(&ask, &live.cwd);
    let grant_detail = exact_grant_detail(&ask, &step);
    // Only a line that Eva read whole can be judged as one.
    let line = step.command.clone().filter(|_| ask.wish.clear);
    let has_secret = crate::secret_values::in_text(&live.db, &step.detail)
        || grant_detail.as_deref().is_some_and(|detail| crate::secret_values::in_text(&live.db, detail))
        || crate::secret_values::in_text(&live.db, &ask.wish.rest);
    let secret = has_secret.then_some(eva_approvals::reason::SECRET_VALUE);
    let rules = live.judged(step.tool, &step.subject, line.as_deref()).with(secret);
    let mode = live.mode();
    let looked = Some(live.second_look(mode, rules.clone(), line.as_deref()));
    Judged { token, ask: Box::new(ask), step, grant_detail, mode, rules, looked }
}

async fn settle_judged<F, Fut>(
    live: &Arc<LiveWorkSession>,
    talk: &mut Talk,
    open: &mut Open,
    looks: &mut Looks,
    judged: Judged,
    send: F,
) where
    F: FnOnce(Vec<Value>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let Judged { token, ask, step, grant_detail, mode: judged_mode, rules, looked } = judged;
    if !looks.take(&ask.key, token) || !talk.waits_for(&ask.key) {
        return;
    }
    let _gate = live.approval_gate.lock().await;
    if !live.is_live() || !talk.waits_for(&ask.key) {
        return;
    }
    // It counts for the mode in which the judge was asked.
    let mode = live.mode();
    let (rules, why) = match looked {
        Some(looked) if mode == judged_mode => (looked.step, looked.why),
        _ => (rules, String::new()),
    };
    let folder_key = live.folder_key();
    let (mut allows, single_owner) = live
        .inner
        .lock()
        .map(|mut g| {
            live.sync_grants(&mut g);
            (g.session_allows.clone(), g.grant_owner.is_some())
        })
        .unwrap_or_default();
    let grant_clean = grant_detail.is_some()
        && ask.wish.clear
        && step.subject.unclear.is_none()
        && step.also.is_empty()
        && folder_key.is_some();
    if !grant_clean || !single_owner {
        allows.clear();
    }
    let eval_detail = grant_detail.as_deref().unwrap_or(&step.detail);
    let what = step.command.clone().unwrap_or_else(|| step.subject.summary.clone());
    match crate::work_policy::evaluate(mode, &allows, &live.cwd, step.tool, eval_detail, &step.subject, &rules) {
        PolicyDecision::Refuse { reason } => {
            talk.decide(&ask.key, false);
            let _ = send(talk.take_out()).await;
            live.note_refused(step.tool, &what, &reason);
        }
        PolicyDecision::AutoAllow { reason } => {
            let reason = if why.is_empty() { reason } else { why };
            talk.decide(&ask.key, true);
            if send(talk.take_out()).await.is_err() {
                live.append_event("status", json!({"state": "warn", "text": "Eva could not deliver this approval to the agent."}));
                return;
            }
            live.db.append_audit(
                "policy-engine",
                "work_session_auto_allow",
                &format!("session={} trust={} tool={} reason={reason}", live.id, live.trust_mode().as_str(), step.tool),
            );
            if live.runs_only_because_everything_does(&rules) {
                live.note_automatic(step.tool, &what, &reason);
            } else {
                live.append_event("status", json!({"state": "policy_auto_approved", "tool_name": step.tool, "command": what, "text": reason}));
            }
        }
        PolicyDecision::AskHuman { reason: raw_reason, irreversible } => {
            let (outside_folder, grant) = crate::work_policy::work_approval_metadata(
                step.tool,
                eval_detail,
                &rules,
                &live.cwd,
            );
            // What Eva could not read whole can be allowed once and never as a kind.
            let grant = grant.filter(|_| single_owner && !irreversible && grant_clean);
            let reason = grant.as_ref().map(|g| g.describe(&raw_reason)).unwrap_or_else(|| raw_reason.clone());
            let request = format!("acp_{}", Uuid::new_v4().simple());
            let mut pending = PendingApproval {
                request_id: request.clone(),
                tool_name: step.tool.into(),
                title: acp_agents::one_line(&ask.call.title, 300),
                detail: step.detail.clone(),
                command: step.command,
                path: step.subject.path.clone(),
                summary: step.subject.summary.clone(),
                options: vec!["Allow once".into(), "Deny".into()],
                irreversible,
                reason,
                outside_folder,
                session_allow_key: grant.as_ref().map(|g| g.key().to_string()),
                grant,
                covered: asking::everything_runs(&rules),
                step: rules,
                folder: live.cwd.display().to_string(),
                also: step.also,
                created_at: now_iso(),
                ..PendingApproval::default()
            };
            let event = if let Ok(mut inner) = live.inner.lock() {
                live.sync_grants(&mut inner);
                let grant_still_valid = pending.grant.is_some()
                    && inner.grant_owner.is_some()
                    && live.mode_locked(&inner) == mode
                    && live.folder_key() == folder_key;
                if grant_still_valid {
                    if let Some(detail) = grant_detail {
                        inner.pending_grants.insert(
                            request.clone(),
                            asking::PendingGrantMeta {
                                mode,
                                folder_key,
                                native_args: None,
                                omp_detail: Some(detail),
                            },
                        );
                    }
                } else if pending.grant.is_some() {
                    pending.grant = None;
                    pending.session_allow_key = None;
                    pending.reason = raw_reason;
                }
                let event = pending.event(&step.detail);
                open.0.insert(request, (ask.key.clone(), None));
                inner.pending_approvals.push(pending);
                Some(event)
            } else {
                None
            };
            if let Some(event) = event {
                live.set_status("needs_you", None);
                live.append_event("approval_request", event);
            }
        }
    }
}

fn apply_reply(talk: &mut Talk, open: &mut Open, reply: Reply) {
    match reply {
        Reply::Step { request, yes } => if let Some((key, _)) = open.0.remove(&request) { talk.decide(&key, yes); },
        Reply::Form { request, answers } => if let Some((key, Some(form))) = open.0.remove(&request) {
            talk.fill(&key, answers.map(|given| form.answers(&given)));
        },
    }
}

fn take_back_requests(live: &LiveWorkSession, open: &mut Open, requests: Vec<String>) {
    for request in requests {
        open.0.remove(&request);
        let was_there = live.inner.lock().is_ok_and(|mut inner| {
            inner.pending_grants.remove(&request);
            let before = inner.pending_approvals.len() + inner.pending_questions.len();
            inner.pending_approvals.retain(|one| one.request_id != request);
            inner.pending_questions.retain(|one| one.request_id != request);
            before != inner.pending_approvals.len() + inner.pending_questions.len()
        });
        if was_there {
            live.refresh_status_from_pending();
            live.append_event("status", json!({"state": "ui_cancelled", "target_id": request}));
        }
    }
}

/// The text of a result, wherever the agent put it, or the result as it came.
fn result_of(call: &Call) -> Value {
    let mut text = String::new();
    for part in [&call.content, &call.output] {
        if text.is_empty() { words_of(part, &mut text, 0); }
    }
    match text.char_indices().nth(RESULT_CHARS) {
        Some((end, _)) => json!(format!("{}\n[Eva shows only the first part of this result.]", &text[..end])),
        None if text.is_empty() && call.content.as_array().is_some_and(|parts| !parts.is_empty()) => call.content.clone(),
        None => json!(text),
    }
}

#[cfg(test)]
pub(super) struct TestDriver {
    live: Arc<LiveWorkSession>,
    talk: Talk,
    open: Open,
    looks: Looks,
    replies: mpsc::UnboundedReceiver<Reply>,
    pub(super) sent: Vec<Value>,
}

#[cfg(test)]
impl TestDriver {
    pub(super) fn new(live: Arc<LiveWorkSession>) -> Self {
        let folder = live.cwd.to_string_lossy().into_owned();
        let mut talk = Talk::new(&folder, crate::VERSION, true);
        let init_id = talk.take_out()[0]["id"].clone();
        let events = talk.take(&json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "test-acp", "version": "1.0.0"},
                "agentCapabilities": {"loadSession": false}
            }
        }));
        assert!(events.iter().any(|e| matches!(e, Event::Hello(_))));
        talk.open(Rules::default());
        let open_id = talk.take_out()[0]["id"].clone();
        let events = talk.take(&json!({
            "jsonrpc": "2.0",
            "id": open_id,
            "result": {"sessionId": "acp-test-1"}
        }));
        assert!(events.iter().any(|e| matches!(e, Event::Opened(_))));
        let _ = talk.prompt("test");
        let _ = talk.take_out();
        let (tx, replies) = mpsc::unbounded_channel();
        *live.acp.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        Self { live, talk, open: Open::default(), looks: Looks::default(), replies, sent: Vec::new() }
    }

    pub(super) async fn ask(&mut self, id: Value, call_id: &str, kind: &str, title: &str, input: Value, content: Value) {
        if let Some(judged) = self.stage(id, call_id, kind, title, input, content) {
            self.settle_one(judged).await;
        }
    }

    pub(super) fn stage(
        &mut self,
        id: Value,
        call_id: &str,
        kind: &str,
        title: &str,
        input: Value,
        content: Value,
    ) -> Option<Judged> {
        let mut update = json!({
            "sessionUpdate": "tool_call",
            "toolCallId": call_id,
            "title": title,
            "kind": kind,
            "status": "pending",
        });
        if !input.is_null() {
            update["rawInput"] = input;
        }
        if !content.is_null() {
            update["content"] = content;
        }
        let _ = self.talk.take(&json!({
            "jsonrpc": "2.0",
            "method": "session/update",
            "params": {"sessionId": "acp-test-1", "update": update}
        }));
        let events = self.talk.take(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/request_permission",
            "params": {
                "sessionId": "acp-test-1",
                "toolCall": {"toolCallId": call_id},
                "options": [
                    {"optionId": "always", "kind": "allow_always", "name": "Always"},
                    {"optionId": "yes", "kind": "allow_once", "name": "Yes"},
                    {"optionId": "no", "kind": "reject_once", "name": "No"}
                ]
            }
        }));
        events.into_iter().find_map(|event| match event {
            Event::Asks(ask) => {
                let token = self.looks.register(&ask.key);
                Some(judge_permission(&self.live, token, ask))
            }
            _ => None,
        })
    }

    pub(super) async fn settle_one(&mut self, judged: Judged) {
        let sent = &mut self.sent;
        settle_judged(&self.live, &mut self.talk, &mut self.open, &mut self.looks, judged, |frames| {
            sent.extend(frames);
            std::future::ready(Ok(()))
        })
        .await;
    }

    pub(super) fn drain_replies(&mut self) {
        while let Ok(reply) = self.replies.try_recv() {
            apply_reply(&mut self.talk, &mut self.open, reply);
            self.sent.extend(self.talk.take_out());
        }
    }

    pub(super) fn withdraw(&mut self, id: Value) {
        let events = self.talk.take(&json!({
            "jsonrpc": "2.0",
            "method": "$/cancel_request",
            "params": {"requestId": id}
        }));
        for event in events {
            if let Event::Withdrawn(key) = event {
                self.looks.remove(&key);
                let gone: Vec<String> = self
                    .open
                    .0
                    .iter()
                    .filter(|(_, (open, _))| *open == key)
                    .map(|(request, _)| request.clone())
                    .collect();
                take_back_requests(&self.live, &mut self.open, gone);
            }
        }
    }

    pub(super) fn close_open(&mut self) {
        self.looks.clear();
        let all = self.open.0.keys().cloned().collect();
        take_back_requests(&self.live, &mut self.open, all);
    }

    pub(super) fn last_option(&self) -> Option<&str> {
        self.sent.last()?.pointer("/result/outcome/optionId")?.as_str()
    }
}

#[cfg(test)]
impl Drop for TestDriver {
    fn drop(&mut self) {
        *self.live.acp.0.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}
