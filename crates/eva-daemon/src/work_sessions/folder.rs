//! The question about a folder that brings programs, before the agent of a session starts there.
//! It comes when the session opens. Claude Code, Codex and Eva Native also ask before a message when
//! something changed since. The message stays in the list of what waits until the answer is there, so
//! neither Stop nor a restart of Eva loses it. OMP starts with its session, so it starts after the answer.
use super::*;
use crate::folder_trust::{needs_a_yes, question, Card, LOOK, TOOL};
use tokio::sync::oneshot;

const FIRST: &str = "Answer the question about the folder first.";

/// What the session knows about its question.
#[derive(Default)]
pub(super) struct Folder {
    /// What was asked about already. Each of it is asked once in a session.
    asked: HashSet<String>,
    /// The session has just opened, and did not ask yet.
    door: bool,
    /// How often the person pressed Stop. A question that was on its way then does not come.
    stops: u32,
    reply: Option<oneshot::Sender<Reply>>,
    /// OMP starts after the answer.
    pub(super) holds: bool,
    early: VecDeque<Early>,
}

#[cfg(test)]
impl Folder {
    pub(super) fn reply_waits(&self) -> bool { self.reply.is_some() }
    pub(super) fn at_the_door(&self) -> bool { self.door }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reply {
    /// Yes, no, or left without an answer. What is kept says which.
    Over,
    /// The folder is no longer what the card said.
    Changed,
    /// The person pressed Stop.
    Stopped,
}

/// A message that came while the question stood.
struct Early {
    /// The same message in the list of what waits.
    shown: String,
    actor: String,
    mode: String,
    message: String,
    submission_id: Option<String>,
    images: Vec<omp_images::Image>,
    files: Vec<String>,
}

pub(super) struct Asked {
    request: String,
    checksum: String,
    wait: Duration,
    reply: oneshot::Receiver<Reply>,
}

impl LiveInner {
    pub(super) fn asks_about_folder(&self) -> bool { self.pending_approvals.iter().any(|a| a.tool_name == TOOL) }

    /// Messages that waited for the start go one after the other, each in its turn.
    pub(super) fn keep_for_later(&mut self, held: &mut Vec<QueuedMessage>) {
        let (later, now) = std::mem::take(held).into_iter().partition(|item| self.folder.early.iter().any(|early| early.shown == item.id));
        *held = now;
        self.queue = Vec::into_iter(later).chain(self.queue.drain(..)).collect();
    }
}

impl LiveWorkSession {
    /// The name under which [`crate::folder_trust`] knows the agent, when it can start something here.
    fn starts_programs(&self) -> Option<&'static str> {
        match self.harness {
            HarnessKind::Claude | HarnessKind::Codex | HarnessKind::Omp | HarnessKind::Acp(_) => Some(self.harness.as_str()),
            HarnessKind::Eva if self.native_tools => Some("eva"),
            _ => None,
        }
    }

    /// Whether every Git command runs without a question.
    fn asks_nothing(&self) -> bool { matches!(self.mode(), eva_approvals::Mode::Everything(_)) }

    /// Put the question on the page, when there is one. Work that a plan gave to an agent has nobody
    /// who waits for it.
    pub(super) fn ask_about_folder(&self) -> Option<Asked> {
        if self.assignment.is_some() {
            return None;
        }
        let stops = self.inner.lock().unwrap_or_else(|p| p.into_inner()).folder.stops;
        let mut ask = question(&self.db.data_dir(), self.starts_programs()?, &self.cwd)?;
        if self.asks_nothing() {
            ask = ask.where_nothing_asks()?;
        }
        let wait = Duration::from_secs(self.cfg.chat.approval_wait_secs.max(1));
        let mut card = Card::of(&ask, &self.cwd, wait);
        if let Some(name) = needs_a_yes(self.harness.as_str(), &self.cwd) {
            card.needs_a_yes(name, wait);
        }
        let request = format!("folder_{}", Uuid::new_v4().simple());
        let (send, reply) = oneshot::channel();
        let pending = PendingApproval {
            request_id: request.clone(),
            tool_name: TOOL.into(),
            title: eva_trust::QUESTION.into(),
            summary: eva_trust::QUESTION.into(),
            detail: card.text(),
            options: vec![card.yes.clone(), card.no.clone()],
            trust: Some(card),
            created_at: now_iso(),
            ..Default::default()
        };
        {
            let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
            if !status_is_live(&inner.status) || (inner.folder.stops != stops && !inner.folder.holds) || !inner.folder.asked.insert(ask.found.checksum.clone()) {
                return None;
            }
            // The turn before is over. A Stop now is for the question.
            inner.running_turn &= inner.folder.holds;
            inner.folder.reply = Some(send);
            inner.pending_approvals.push(pending.clone());
            self.apply_status(&mut inner, "needs_you", None, None);
        }
        self.append_event("approval_request", pending.event(&pending.detail));
        Some(Asked { request, checksum: ask.found.checksum, wait, reply })
    }

    /// Whether it is time to look at the folder: the session opened, or a message waits. A Stop from
    /// before is over.
    pub(super) fn comes_to_the_folder(&self, stops: &mut mpsc::UnboundedReceiver<()>) -> bool {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while stops.try_recv().is_ok() {}
        std::mem::take(&mut inner.folder.door) || inner.has_waiting()
    }

    /// The question left without an answer comes again before the next message.
    fn ask_again(&self, checksum: &str) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).folder.asked.remove(checksum);
    }

    /// Ask before the next message is taken, and wait for the answer. It may be Stop, or the end of
    /// the session.
    pub(super) async fn about_folder(&self, stop: &mut mpsc::UnboundedReceiver<()>, interrupt: &mut mpsc::UnboundedReceiver<()>) -> vendor::Dispatch {
        while let Some(asked) = self.ask_about_folder() {
            let (request, checksum) = (asked.request.clone(), asked.checksum.clone());
            let reply = tokio::select! {
                biased;
                _ = stop.recv() => {
                    self.close_card(&request, "the session ended");
                    return vendor::Dispatch::Stopped;
                }
                Some(()) = interrupt.recv() => Reply::Stopped,
                reply = self.folder_reply(asked) => reply,
            };
            if !self.is_live() {
                return vendor::Dispatch::Stopped;
            }
            if reply == Reply::Stopped {
                self.close_card(&request, "you pressed Stop");
                self.ask_again(&checksum);
                return vendor::Dispatch::Cancelled;
            }
            if reply != Reply::Changed {
                break;
            }
        }
        self.say_what_git_starts();
        vendor::Dispatch::Ready
    }

    async fn folder_reply(&self, mut asked: Asked) -> Reply {
        let until = tokio::time::Instant::now() + asked.wait;
        loop {
            match tokio::time::timeout_at(until.min(tokio::time::Instant::now() + LOOK), &mut asked.reply).await {
                Ok(reply) => return reply.unwrap_or(Reply::Over),
                Err(_) if !self.is_live() => return Reply::Over,
                Err(_) => {}
            }
            // Another session, Chat or the terminal can have the answer for the same folder.
            if eva_trust::answered(&self.db.data_dir(), &self.cwd, &asked.checksum).is_some() {
                self.close_card(&asked.request, "you answered it elsewhere");
                return Reply::Over;
            }
            if tokio::time::Instant::now() >= until {
                self.close_card(&asked.request, "nobody answered");
                if !self.inner.lock().unwrap_or_else(|p| p.into_inner()).has_waiting() {
                    self.ask_again(&asked.checksum);
                }
                return Reply::Over;
            }
        }
    }

    /// Take the card away without an answer.
    fn close_card(&self, request: &str, why: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let before = inner.pending_approvals.len();
        inner.pending_approvals.retain(|a| a.request_id != request);
        let gone = inner.pending_approvals.len() < before;
        drop(inner);
        if gone {
            self.card_closed(request, why);
        }
    }

    fn card_closed(&self, request: &str, why: &str) {
        self.refresh_status_from_pending();
        self.append_event("status", json!({"state": "expired", "text": format!("The question about the folder is closed: {why}."), "approvals": 1, "questions": 0, "request_ids": [request]}));
    }

    /// The person pressed Stop while the question stands. An answer that came first counts.
    pub(super) fn stop_folder_question(&self) {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        inner.folder.stops = inner.folder.stops.wrapping_add(1);
        // What was written stays in the list of what waits, as after every Stop.
        inner.folder.early.clear();
        inner.queue.iter_mut().for_each(|item| item.goes_on = false);
        let Some(at) = inner.pending_approvals.iter().position(|a| a.tool_name == TOOL) else { return };
        let card = inner.pending_approvals.remove(at);
        let reply = inner.folder.reply.take();
        drop(inner);
        self.card_closed(&card.request_id, "you pressed Stop");
        if let Some(reply) = reply {
            let _ = reply.send(Reply::Stopped);
        }
    }

    /// Without a yes, programs in the folder's Git settings wait for a question at the command that
    /// could start them. The timeline says so once, also where nobody was asked.
    pub(super) fn say_what_git_starts(&self) {
        if !matches!(self.harness, HarnessKind::Eva | HarnessKind::Omp | HarnessKind::Acp(_)) || self.asks_nothing() {
            return;
        }
        let asks = self.starts_programs().and_then(|tool| question(&self.db.data_dir(), tool, &self.cwd));
        let Some(ask) = asks.filter(|ask| !ask.found.of(eva_trust::Tool::Git).is_empty()) else { return };
        if !self.said_about(&ask.found.checksum) {
            let text = format!("{} {} To allow them, run eva trust yes in this folder.", eva_approvals::visible(&ask.brings()), ask.without_a_yes());
            self.append_event("status", json!({"state": "warn", "text": text, "brings": ask.found.checksum}));
        }
    }

    /// Whether the timeline already names what this folder brings.
    pub(super) fn said_about(&self, checksum: &str) -> bool {
        self.db.open_conn().ok().is_some_and(|conn| {
            let known = "SELECT 1 FROM work_session_events WHERE session_id = ?1 AND kind = 'status' AND instr(payload_json, ?2)";
            conn.query_row(known, [&self.id, checksum], |_| Ok(())).is_ok()
        })
    }

    /// Whether OMP waits for the answer about its folder.
    pub(super) fn holds_for_folder(&self) -> bool {
        self.inner.lock().is_ok_and(|inner| inner.folder.holds)
    }

    /// Keep a message until OMP has started. It stands in the list of what waits, so a restart of
    /// Eva does not lose it.
    pub(super) fn keep_early(&self, actor: &str, mode: &str, message: &str, submission_id: Option<&str>, with: &With<'_>) -> Result<(), WorkSessionError> {
        // It is saved with the list, so a key in it is taken out here.
        let message = self.db.secrets_vault.obfuscate_if_enabled(&self.db, message).text;
        let message = message.as_str();
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        if !inner.folder.holds {
            return Err(WorkSessionError::conflict("session_busy", "OMP is starting. Send the message again."));
        }
        if submission_id.is_some_and(|id| inner.folder.early.iter().any(|early| early.submission_id.as_deref() == Some(id))) {
            return Ok(());
        }
        let shown = QueuedMessage { held: true, goes_on: true, ..QueuedMessage::new(if mode == "steer" { "steer" } else { "queue" }, message, submission_id.map(str::to_string)) };
        inner.folder.early.push_back(Early {
            shown: shown.id.clone(),
            actor: actor.into(),
            mode: mode.into(),
            message: message.into(),
            submission_id: submission_id.map(str::to_string),
            images: with.images.to_vec(),
            files: with.files.to_vec(),
        });
        inner.queue.push_back(shown);
        drop(inner);
        self.emit_queue_update();
        Ok(())
    }

    /// The next message that waited for the start. After the last one, messages go their usual way.
    fn next_early(&self) -> Option<Early> {
        let mut inner = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while let Some(early) = inner.folder.early.pop_front() {
            // The person may have taken it out of the list again.
            if let Some(at) = inner.queue.iter().position(|item| item.id == early.shown) {
                inner.queue.remove(at);
                return Some(early);
            }
        }
        inner.folder.holds = false;
        None
    }
}

pub(super) fn refused_while_it_waits() -> WorkSessionError {
    WorkSessionError::conflict("folder_question", FIRST)
}

impl WorkSessionManager {
    /// The session is open and can take a message. For OMP the question came before that.
    pub(super) async fn open_the_door(&self, live: &LiveWorkSession) {
        if let Some(DriverControl::Queued { wake, .. }) = live.driver.lock().await.as_ref() {
            live.inner.lock().unwrap_or_else(|p| p.into_inner()).folder.door = true;
            wake.notify_one();
        }
    }

    /// The answer to the question about the folder, when `request` is one. Nothing but a person
    /// answers it: no mode of the session, and no "Allow everything".
    pub(super) fn answer_folder(&self, live: &LiveWorkSession, actor: &str, request: &str, decision: &str, by_mode: bool) -> Option<Result<WorkSession, WorkSessionError>> {
        let is_it = |a: &PendingApproval| a.request_id == request && a.tool_name == TOOL;
        let checksum = {
            let inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.pending_approvals.iter().find(|a| is_it(a))?.trust.as_ref()?.checksum.clone()
        };
        let trusted = match decision {
            _ if by_mode => return Some(Err(WorkSessionError::conflict("needs_a_person", "Only a person can answer this question."))),
            "allow" => Some(true),
            "deny" => Some(false),
            "later" => None,
            _ => return Some(Err(WorkSessionError::bad_request("invalid_decision", "Answer yes, or work without them. The answer is kept either way."))),
        };
        // The card goes first, so that of two answers only one is kept.
        let (card, sender) = {
            let mut inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            let Some(at) = inner.pending_approvals.iter().position(is_it) else {
                return Some(Err(WorkSessionError::not_found("This question was answered already.")));
            };
            live.wrote(&mut inner, actor);
            (inner.pending_approvals.remove(at), inner.folder.reply.take())
        };
        let mut reply = Reply::Over;
        let mut failed = None;
        if let Some(trusted) = trusted {
            if let Err(why) = eva_trust::remember(&self.db.data_dir(), &live.cwd, &checksum, trusted) {
                if eva_trust::look(&live.cwd).checksum == checksum {
                    // It could not be saved, so the question still stands while somebody waits for it.
                    if sender.as_ref().is_some_and(|sender| !sender.is_closed()) {
                        let mut inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
                        inner.pending_approvals.push(card);
                        inner.folder.reply = sender;
                    }
                    return Some(Err(WorkSessionError::Internal(why)));
                }
                reply = Reply::Changed;
                failed = Some(why);
            }
        }
        live.refresh_status_from_pending();
        // OMP and some others do not start where they cannot leave out what the folder sets for them.
        let refuses = trusted != Some(true) && needs_a_yes(live.harness.as_str(), &live.cwd).is_some();
        let name = live.harness.label();
        let (no, open) = (
            format!("You said no for this folder, so {name} does not start here."),
            format!("Left without an answer. Nothing was kept, and {name} does not start here without a yes."),
        );
        let said = match (trusted, reply) {
            (Some(false), Reply::Over) if refuses => &*no,
            (None, _) if refuses => &*open,
            (_, Reply::Changed) => "The folder changed meanwhile, so nothing was kept.",
            (Some(true), _) => "You trust this folder, so its programs may run.",
            (Some(false), _) => "The agent works without the programs of this folder.",
            (None, _) => "Left without an answer. Nothing was kept, and the agent works without the programs of this folder.",
        };
        match trusted.filter(|_| reply == Reply::Over) {
            Some(trusted) => {
                let decision = if trusted { "allow" } else { "deny" };
                live.append_event("status", json!({"state": "approval_decided", "request_id": request, "tool_name": TOOL, "decision": decision, "by_mode": false, "text": said}));
                self.db.append_audit(actor, "folder_trust", &format!("folder={} answer={}", live.cwd.display(), if trusted { "trusted" } else { "without" }));
            }
            None => drop(live.append_event("status", json!({"state": "expired", "text": said, "approvals": 1, "questions": 0, "request_ids": [request]}))),
        }
        if let Some(sender) = sender {
            let _ = sender.send(reply);
        }
        Some(match failed {
            Some(why) => Err(WorkSessionError::conflict("folder_changed", why)),
            None => self.get_session(&live.id),
        })
    }

    /// Whether an agent that stays open has to wait with its start. The question is on the page then.
    pub(super) fn holds_start(&self, live: &LiveWorkSession) -> Option<Asked> {
        if !matches!(live.harness, HarnessKind::Omp | HarnessKind::Acp(_)) {
            return None;
        }
        // Before the card, so that no message slips past it.
        live.inner.lock().unwrap_or_else(|p| p.into_inner()).folder.holds = true;
        let asked = live.ask_about_folder();
        if asked.is_none() {
            live.inner.lock().unwrap_or_else(|p| p.into_inner()).folder.holds = false;
            live.say_what_git_starts();
        }
        asked
    }

    /// Wait for the answer. False when the session ended meanwhile.
    pub(super) async fn folder_answered(&self, live: &LiveWorkSession, asked: Asked) -> bool {
        let mut next = Some(asked);
        while let Some(asked) = next.take() {
            if live.folder_reply(asked).await == Reply::Changed {
                next = live.ask_about_folder();
            }
        }
        live.say_what_git_starts();
        live.set_status_text("starting", Some(&format!("Starting {}", live.harness.label())), None);
        live.is_live()
    }

    /// Send what was written while the question stood. The type is named, because a message can start
    /// a session again, which can ask again.
    pub(super) fn send_early(self: &Arc<Self>, live: &Arc<LiveWorkSession>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let (manager, live) = (Arc::clone(self), Arc::clone(live));
        Box::pin(async move {
            while let Some(early) = live.next_early() {
                live.emit_queue_update();
                let with = With { images: &early.images, files: &early.files, early: true, ..With::default() };
                // An error is an event of the session already.
                let _ = manager.send_input_with(&early.actor, &live.id, &early.mode, &early.message, early.submission_id.as_deref(), with).await;
            }
        })
    }

    /// OMP could not start after the answer.
    pub(super) fn start_failed(&self, live: &Arc<LiveWorkSession>, why: &str) {
        let waits = {
            let mut inner = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            inner.folder.holds = false;
            inner.queue.iter_mut().for_each(|item| item.goes_on = false);
            !inner.queue.is_empty()
        };
        if waits {
            // What was written is there when the session goes on.
            live.emit_queue_update();
        }
        if live.status() != "ended" {
            live.mark_failed(why, None, &[]);
        }
        self.remove_live(live);
    }
}
