//! Stop works the same way for every agent: it ends the running turn and holds the messages that
//! were waiting. A held message runs only when the owner sends it, or sends another message.
//! Messages that still waited when Eva or the agent stopped are held in the same way.
use super::*;

/// Goes before the first message after a Stop. The timeline shows only the owner's own words.
pub(super) const NOTE: &str = "[The owner pressed Stop on the previous request. Do not continue it unless this message asks for it.]";

impl QueuedMessage {
    pub(super) fn new(mode: &str, message: &str, submission_id: Option<String>) -> Self {
        Self {
            id: Uuid::new_v4().simple().to_string(),
            mode: mode.to_string(),
            message: message.to_string(),
            submission_id,
            created_at: now_iso(),
            held: false,
            goes_on: false,
            files: Vec::new(),
            own: OwnWords::default(),
        }
    }

    fn rpc_queue(&self) -> &'static str {
        if self.mode == "steer" {
            "steering"
        } else {
            "followUp"
        }
    }
}

/// Find the message by id or position. OMP owns live follow-ups until it confirms removal.
pub(super) fn take_queued(queue: &mut VecDeque<QueuedMessage>, item: &str, omp: bool) -> Result<QueuedMessage, WorkSessionError> {
    let missing = || WorkSessionError::bad_request("invalid_queue_index", "That message is no longer waiting.");
    let at = queue.iter().position(|q| q.id == item).or_else(|| item.parse::<usize>().ok()).ok_or_else(missing)?;
    if omp && queue.get(at).is_some_and(|q| !q.held) {
        return Ok(queue[at].clone());
    }
    queue.remove(at).ok_or_else(missing)
}

/// What `queue_update` tells the page, and what a restart reads back.
pub(super) fn queue_payload(items: &[QueuedMessage]) -> Value {
    let (steering, follow_up): (Vec<_>, Vec<_>) = items.iter().partition(|q| q.mode == "steer");
    let words = |list: Vec<&QueuedMessage>| list.into_iter().map(|q| q.message.clone()).collect::<Vec<_>>();
    json!({ "items": items, "steering": words(steering), "follow_up": words(follow_up) })
}

/// The messages that still waited when the agent of a session stopped, now on hold.
pub(super) fn saved_queue(db: &EvaDb, session_id: &str) -> VecDeque<QueuedMessage> {
    // Only what was written since the agent last started counts.
    let last = last_event(
        db,
        "SELECT payload_json FROM work_session_events WHERE session_id = ?1 AND (kind = 'queue_update'
            OR (kind = 'session_status' AND payload_json LIKE '%\"status\":\"starting\"%'))
         ORDER BY seq DESC LIMIT 1",
        session_id,
    );
    let mut queue: VecDeque<QueuedMessage> = last
        .and_then(|mut p| serde_json::from_value(p["items"].take()).ok())
        .unwrap_or_default();
    queue.iter_mut().for_each(|q| (q.held, q.goes_on) = (true, false));
    queue
}

fn last_event(db: &EvaDb, sql: &str, session_id: &str) -> Option<Value> {
    let conn = db.open_conn().ok()?;
    let raw: String = conn.query_row(sql, params![session_id], |r| r.get(0)).ok()?;
    serde_json::from_str(&raw).ok()
}

impl LiveInner {
    /// Messages that will run without the owner doing anything.
    pub(super) fn has_waiting(&self) -> bool {
        self.queue.iter().any(|q| !q.held)
    }

    fn noted(&mut self, message: &str) -> String {
        // A slash command must stay the first thing the agent reads.
        if message.starts_with(['/', '!']) || !std::mem::take(&mut self.stopped) {
            return message.to_string();
        }
        format!("{NOTE}\n\n{message}")
    }

    pub(super) fn take_waiting(&mut self, item: &str) -> Option<QueuedMessage> {
        let at = self.queue.iter().position(|q| q.id == item)?;
        self.queue.remove(at)
    }

    pub(super) fn take_all_held(&mut self) -> Vec<QueuedMessage> {
        let (held, rest): (Vec<_>, Vec<_>) = self.queue.drain(..).partition(|q| q.held);
        self.queue = rest.into();
        held
    }
}

impl LiveWorkSession {
    /// The state for somebody who waits for the answer to a message. Between its arrival and the
    /// start of its turn the session itself still says "idle".
    pub(crate) fn status_with_waiting(&self) -> String {
        let g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let waiting_repair = g.status == "needs_you"
            && g.pending_approvals.is_empty()
            && g.pending_questions.is_empty();
        if (g.status == "idle" || waiting_repair) && (g.running_turn || g.has_waiting()) {
            "running".into()
        } else {
            g.status.clone()
        }
    }

    #[cfg(test)]
    pub(crate) fn hold_for_a_test(&self, message: &str) {
        self.hold_again(vec![QueuedMessage::new("queue", message, None)]);
    }

    /// Take the next message that may run, and count its turn as running from here on: a Stop
    /// pressed after this cancels it, a Stop pressed earlier does not.
    pub(super) fn next_queued(
        &self,
        stops: &mut mpsc::UnboundedReceiver<()>,
    ) -> Option<QueuedMessage> {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        while stops.try_recv().is_ok() {}
        let at = g.queue.iter().position(|q| !q.held)?;
        let mut item = g.queue.remove(at)?;
        g.running_turn = true;
        if self.native_tools {
            // Eva Native appends TURN_STOPPED_BY_PERSON into the session file itself on Stop.
            g.stopped = false;
        } else {
            item.message = g.noted(&item.message);
        }
        Some(item)
    }

    /// Consume whether the owner pressed Stop on the running turn.
    pub(super) fn take_stop(&self) -> bool {
        std::mem::take(&mut self.inner.lock().unwrap_or_else(|p| p.into_inner()).stopped)
    }

    /// The owner pressed Stop. True when a turn was running.
    pub(super) fn note_stop(&self) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        // An agent that waits for the answer about its folder has begun nothing.
        let running = g.running_turn && !g.folder.holds;
        g.stopped |= running;
        // OMP keeps its own queue, so `hold_omp` takes those messages back one by one.
        if self.harness != HarnessKind::Omp {
            g.queue.iter_mut().for_each(|q| q.held = true);
        }
        running
    }

    /// Follow OMP's own queue, and keep the messages Eva holds back from it.
    pub(super) fn follow_omp_queue(&self, payload: &Value) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let mut queue = VecDeque::from(g.take_all_held());
        let mut known = Vec::from(std::mem::take(&mut g.queue));
        for (key, mode) in [("steering", "steer"), ("follow_up", "queue")] {
            for message in payload[key].as_array().into_iter().flatten().filter_map(Value::as_str) {
                let same = known.iter().position(|q| q.mode == mode && q.message == message);
                queue.push_back(match same {
                    Some(at) => known.remove(at),
                    None => QueuedMessage::new(mode, message, None),
                });
            }
        }
        g.queue = queue;
    }

    /// Put messages back in front, still held, after the agent did not take them.
    pub(super) fn hold_again(&self, items: Vec<QueuedMessage>) {
        let mut g = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        for mut item in items.into_iter().rev() {
            item.held = true;
            g.queue.push_front(item);
        }
    }

    pub(super) fn note_held_sent(&self, item: &QueuedMessage) {
        self.append_event(
            "status",
            json!({ "state": "held_sent", "text": "Sent the waiting message.", "message": item.message, "files": item.files }),
        );
    }

    /// The message as the agent gets it, with the note about a stopped request when one applies.
    pub(super) fn noted(&self, message: &str) -> String {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).noted(message)
    }

    pub(super) fn keep_stop_note(&self) {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).stopped = true;
    }
}

/// Take back what OMP has not read yet. A message OMP already took stays with OMP.
pub(super) async fn hold_omp(live: &LiveWorkSession, client: &OmpRpcClient) {
    let (_, _, queue, _) = live.snapshot_details();
    for item in queue.into_iter().filter(|q| !q.held) {
        let reply = client.remove_queued_message(&item.message, item.rpc_queue()).await;
        if reply.is_ok_and(|r| r["removed"] == true) {
            let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            g.take_waiting(&item.id);
            g.queue.push_back(QueuedMessage { held: true, ..item });
        }
    }
}

/// An uncertain answer cannot give the same message to OMP a second time.
pub(super) async fn reclaim_omp(live: &LiveWorkSession, client: &OmpRpcClient, item: &QueuedMessage) -> Result<(), WorkSessionError> {
    let removed = client
        .remove_queued_message(&item.message, item.rpc_queue())
        .await
        .ok()
        .and_then(|reply| reply["removed"].as_bool())
        .ok_or_else(|| WorkSessionError::conflict("queue_unknown", "OMP could not confirm whether it took this message. Check the conversation before sending it again."))?;
    live.inner.lock().unwrap_or_else(|p| p.into_inner()).take_waiting(&item.id);
    if !removed {
        live.emit_queue_update();
        return Err(WorkSessionError::conflict(
            "already_delivered",
            "The agent already received this message, so it can no longer be removed.",
        ));
    }
    Ok(())
}

/// After a restart: whether the last thing that happened to a turn was a Stop.
pub(super) fn last_turn_was_stopped(db: &EvaDb, session_id: &str) -> bool {
    last_event(
        db,
        "SELECT payload_json FROM work_session_events WHERE session_id = ?1 AND (kind = 'user_message'
            OR (kind = 'status' AND payload_json LIKE '%\"interrupt_requested\"%'))
         ORDER BY seq DESC LIMIT 1",
        session_id,
    )
    .is_some_and(|p| p["state"] == "interrupt_requested" && p["running"] == true)
}

impl WorkSessionManager {
    /// The messages that wait in a session. One that stopped and can go on keeps them on hold.
    pub(crate) fn waiting_messages(&self, id: &str) -> Vec<QueuedMessage> {
        match self.live_handle(id) {
            Some(live) => live.snapshot_details().2,
            None if self.get_session(id).is_ok_and(|s| s.resumable) => saved_queue(&self.db, id).into(),
            None => Vec::new(),
        }
    }

    /// Remove a message from a session that stopped, without starting its agent again.
    pub(super) async fn remove_saved(
        &self,
        id: &str,
        item: &str,
    ) -> Result<(QueuedMessage, Vec<QueuedMessage>), WorkSessionError> {
        let _guard = self.resume_lock.lock().await;
        self.get_session(id)?;
        if self.live_handle(id).is_some() {
            return Err(WorkSessionError::conflict("session_live", "The session just started again. Remove the message once more."));
        }
        let mut queue = VecDeque::from(self.waiting_messages(id));
        let removed = take_queued(&mut queue, item, false)?;
        let _ = self.db.mark_work_files(id, &removed.files, false);
        let left = Vec::from(queue);
        self.db
            .open_conn()
            .and_then(|conn| db_append_event(&conn, id, "queue_update", &queue_payload(&left)).map_err(|e| e.to_string()))
            .map_err(WorkSessionError::Internal)?;
        Ok((removed, left))
    }
}
