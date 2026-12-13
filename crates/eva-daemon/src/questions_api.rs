//! Structured multi-question batch broker, live todo tracker, and HTTP API (`/api/questions`).
//!
//! Coordinates concurrent and sequential [`eva_harness::QuestionBatch`] prompts across native
//! `eva-harness` (`ask_user`), FreeHand MCP (`eva_ask_user`), and live chat SSE streams so no
//! batch is ever overwritten or dropped.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Json, Response};
use axum::routing::{get, post};
use axum::Router;
use eva_harness::{
    next_question_batch_id, QuestionAnswer, QuestionBatch, QuestionBatchResponse, QuestionFuture,
    QuestionGate, TodoItem,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{broadcast, oneshot};

use crate::config::EvaConfig;

/// Default maximum time a turn waits for the user to answer a question batch (10 minutes).
pub const DEFAULT_QUESTION_WAIT: Duration = Duration::from_secs(600);

/// Maximum completed question records retained in memory for diagnostics/history.
const MAX_COMPLETED_HISTORY: usize = 100;

/// Live events emitted by [`QuestionBroker`] so SSE chat streams receive real-time updates
/// regardless of whether a question or checklist update came from `eva-harness` or `POST /api/local/mcp`.
#[derive(Debug, Clone)]
pub enum BrokerEvent {
    QuestionsPending {
        dot_id: String,
        thread_id: String,
        batch: QuestionBatch,
    },
    #[allow(dead_code)]
    QuestionsAnswered {
        dot_id: String,
        thread_id: String,
        response: QuestionBatchResponse,
    },
    TodoUpdated {
        dot_id: String,
        thread_id: String,
        items: Vec<TodoItem>,
    },
}

/// Completed question batch kept in broker history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedQuestionBatch {
    pub dot_id: String,
    pub thread_id: String,
    pub batch: QuestionBatch,
    pub response: QuestionBatchResponse,
}

struct PendingBatch {
    batch: QuestionBatch,
    dot_id: String,
    thread_id: String,
    waiter: Option<oneshot::Sender<QuestionBatchResponse>>,
    seq: u64,
}

#[derive(Default)]
struct BrokerInner {
    next_seq: u64,
    pending: HashMap<String, PendingBatch>,
    history: VecDeque<CompletedQuestionBatch>,
    todos: HashMap<(String, String), Vec<TodoItem>>,
    active_thread: Option<(String, String)>,
}

/// Thread-safe broker managing active question batches, async/blocking waiters, history, and live
/// per-thread checklists.
pub struct QuestionBroker {
    inner: Mutex<BrokerInner>,
    events: broadcast::Sender<BrokerEvent>,
}

impl Default for QuestionBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl QuestionBroker {
    /// Create a new empty question broker.
    pub fn new() -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            inner: Mutex::new(BrokerInner::default()),
            events,
        }
    }

    /// Subscribe to live question and todo updates across threads.
    pub fn subscribe(&self) -> broadcast::Receiver<BrokerEvent> {
        self.events.subscribe()
    }

    /// Record the currently active `(dot_id, thread_id)` so external MCP tool calls that omit
    /// explicit thread coordinates attach to the user's open chat stream.
    pub fn set_active_thread(&self, dot_id: &str, thread_id: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.active_thread = Some((dot_id.to_string(), thread_id.to_string()));
    }

    /// Return the most recently active `(dot_id, thread_id)` (defaulting to `("eva", "")`).
    pub fn active_thread(&self) -> (String, String) {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .active_thread
            .clone()
            .unwrap_or_else(|| ("eva".to_string(), String::new()))
    }

    /// Register a new [`QuestionBatch`] for `(dot_id, thread_id)` and return its normalized batch
    /// (with guaranteed collision-free `id`) plus a oneshot receiver for the user's answer.
    pub fn register(
        &self,
        dot_id: &str,
        thread_id: &str,
        mut batch: QuestionBatch,
    ) -> (QuestionBatch, oneshot::Receiver<QuestionBatchResponse>) {
        let (tx, rx) = oneshot::channel();
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let id_empty = batch.id.trim().is_empty();
            let id_taken = guard.pending.contains_key(&batch.id)
                || guard.history.iter().any(|h| h.batch.id == batch.id);
            if id_empty || id_taken {
                batch.id = next_question_batch_id();
                while guard.pending.contains_key(&batch.id) {
                    batch.id = next_question_batch_id();
                }
            }
            guard.next_seq = guard.next_seq.saturating_add(1);
            let seq = guard.next_seq;
            guard.pending.insert(
                batch.id.clone(),
                PendingBatch {
                    batch: batch.clone(),
                    dot_id: dot_id.to_string(),
                    thread_id: thread_id.to_string(),
                    waiter: Some(tx),
                    seq,
                },
            );
        }
        let _ = self.events.send(BrokerEvent::QuestionsPending {
            dot_id: dot_id.to_string(),
            thread_id: thread_id.to_string(),
            batch: batch.clone(),
        });
        (batch, rx)
    }

    /// Resolve a pending batch by ID, wake its waiter, move it to history, and broadcast completion.
    pub fn answer(
        &self,
        batch_id: &str,
        cancelled: bool,
        answers: Vec<QuestionAnswer>,
    ) -> Result<QuestionBatchResponse, String> {
        let entry = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(mut entry) = guard.pending.remove(batch_id) else {
                return Err(format!("Question batch `{batch_id}` was not found or already answered."));
            };
            let response = QuestionBatchResponse {
                batch_id: entry.batch.id.clone(),
                cancelled,
                answers,
            };
            if guard.history.len() >= MAX_COMPLETED_HISTORY {
                guard.history.pop_front();
            }
            guard.history.push_back(CompletedQuestionBatch {
                dot_id: entry.dot_id.clone(),
                thread_id: entry.thread_id.clone(),
                batch: entry.batch.clone(),
                response: response.clone(),
            });
            let waiter = entry.waiter.take();
            (entry.dot_id, entry.thread_id, response, waiter)
        };

        let (dot_id, thread_id, response, waiter) = entry;
        if let Some(tx) = waiter {
            let _ = tx.send(response.clone());
        }
        let _ = self.events.send(BrokerEvent::QuestionsAnswered {
            dot_id,
            thread_id,
            response: response.clone(),
        });
        Ok(response)
    }

    /// Remove a pending batch if the waiting turn timed out or was cancelled.
    pub fn cancel_pending(&self, batch_id: &str) {
        let removed = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.pending.remove(batch_id)
        };
        if let Some(entry) = removed {
            let response = QuestionBatchResponse {
                batch_id: entry.batch.id,
                cancelled: true,
                answers: Vec::new(),
            };
            let _ = self.events.send(BrokerEvent::QuestionsAnswered {
                dot_id: entry.dot_id,
                thread_id: entry.thread_id,
                response,
            });
        }
    }

    /// One destination per chat, with no question text or proposed answers.
    pub fn pending_threads(&self) -> Vec<serde_json::Value> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut counts = std::collections::BTreeMap::new();
        for entry in guard.pending.values() {
            *counts.entry((&entry.dot_id, &entry.thread_id)).or_insert(0) += entry.batch.questions.len();
        }
        counts.into_iter().map(|((dot, thread), count)| {
            json!({"dot_id": dot, "thread_id": thread, "count": count})
        }).collect()
    }

    /// List pending question batches, optionally filtered by `dot_id` and/or `thread_id`,
    /// ordered oldest-first so multi-step prompts appear in deterministic order.
    pub fn list_pending(
        &self,
        dot_id: Option<&str>,
        thread_id: Option<&str>,
    ) -> Vec<QuestionBatch> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut entries: Vec<&PendingBatch> = guard
            .pending
            .values()
            .filter(|entry| {
                let dot_ok = dot_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none_or(|d| entry.dot_id == d);
                let thread_ok = thread_id.is_none_or(|t| entry.thread_id == t);
                dot_ok && thread_ok
            })
            .collect();
        entries.sort_by_key(|e| e.seq);
        entries.into_iter().map(|e| e.batch.clone()).collect()
    }

    /// List completed question batches in history, optionally filtered by `dot_id` and `thread_id`.
    #[allow(dead_code)]
    pub fn list_completed(
        &self,
        dot_id: Option<&str>,
        thread_id: Option<&str>,
    ) -> Vec<CompletedQuestionBatch> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .history
            .iter()
            .filter(|entry| {
                let dot_ok = dot_id
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .is_none_or(|d| entry.dot_id == d);
                let thread_ok = thread_id.is_none_or(|t| entry.thread_id == t);
                dot_ok && thread_ok
            })
            .cloned()
            .collect()
    }

    /// Update the live task checklist for `(dot_id, thread_id)` and broadcast `TodoUpdated`.
    pub fn set_todos(&self, dot_id: &str, thread_id: &str, items: Vec<TodoItem>) {
        {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if items.is_empty() {
                guard
                    .todos
                    .remove(&(dot_id.to_string(), thread_id.to_string()));
            } else {
                guard
                    .todos
                    .insert((dot_id.to_string(), thread_id.to_string()), items.clone());
            }
        }
        let _ = self.events.send(BrokerEvent::TodoUpdated {
            dot_id: dot_id.to_string(),
            thread_id: thread_id.to_string(),
            items,
        });
    }

    /// Read the current live task checklist for `(dot_id, thread_id)`.
    pub fn get_todos(&self, dot_id: &str, thread_id: &str) -> Vec<TodoItem> {
        let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .todos
            .get(&(dot_id.to_string(), thread_id.to_string()))
            .cloned()
            .unwrap_or_default()
    }

    /// Clear the live checklist for `(dot_id, thread_id)` (e.g. when a new turn starts).
    pub fn clear_todos(&self, dot_id: &str, thread_id: &str) {
        let had_items = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .todos
                .remove(&(dot_id.to_string(), thread_id.to_string()))
                .is_some_and(|v| !v.is_empty())
        };
        if had_items {
            let _ = self.events.send(BrokerEvent::TodoUpdated {
                dot_id: dot_id.to_string(),
                thread_id: thread_id.to_string(),
                items: Vec::new(),
            });
        }
    }

    /// Register a question batch and asynchronously await the user's answer up to `timeout`.
    pub async fn ask_async(
        &self,
        dot_id: &str,
        thread_id: &str,
        batch: QuestionBatch,
        timeout: Duration,
    ) -> Result<QuestionBatchResponse, String> {
        let (registered, rx) = self.register(dot_id, thread_id, batch);
        let batch_id = registered.id.clone();
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(response)) => Ok(response),
            Ok(Err(_)) => {
                self.cancel_pending(&batch_id);
                Err("Question waiter closed before an answer arrived.".to_string())
            }
            Err(_) => {
                self.cancel_pending(&batch_id);
                Err("Timed out waiting for the user to answer the questions.".to_string())
            }
        }
    }

    /// Create an [`eva_harness::QuestionGate`] bound to `(dot_id, thread_id)` and `cancel`.
    pub fn make_gate(
        self: &Arc<Self>,
        dot_id: String,
        thread_id: String,
        cancel: Arc<AtomicBool>,
        timeout: Duration,
    ) -> Arc<dyn QuestionGate> {
        Arc::new(BrokerQuestionGate {
            broker: Arc::clone(self),
            dot_id,
            thread_id,
            cancel,
            timeout,
        })
    }
}

/// [`eva_harness::QuestionGate`] backed by [`QuestionBroker`].
pub struct BrokerQuestionGate {
    broker: Arc<QuestionBroker>,
    dot_id: String,
    thread_id: String,
    cancel: Arc<AtomicBool>,
    timeout: Duration,
}

impl QuestionGate for BrokerQuestionGate {
    fn ask(&self, batch: QuestionBatch) -> QuestionFuture<'_> {
        Box::pin(async move {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("The turn was stopped before the questions were answered.".to_string());
            }
            let (registered, mut rx) = self.broker.register(&self.dot_id, &self.thread_id, batch);
            let batch_id = registered.id.clone();
            let deadline = Instant::now() + self.timeout;
            loop {
                if self.cancel.load(Ordering::Relaxed) {
                    self.broker.cancel_pending(&batch_id);
                    return Err("The turn was stopped while waiting for answers.".to_string());
                }
                match rx.try_recv() {
                    Ok(resp) => return Ok(resp),
                    Err(oneshot::error::TryRecvError::Closed) => {
                        self.broker.cancel_pending(&batch_id);
                        return Err("Question batch was closed before an answer arrived.".to_string());
                    }
                    Err(oneshot::error::TryRecvError::Empty) => {}
                }
                if Instant::now() >= deadline {
                    self.broker.cancel_pending(&batch_id);
                    return Err("Timed out waiting for your answers.".to_string());
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
    }

    fn ask_blocking(&self, batch: QuestionBatch) -> Result<QuestionBatchResponse, String> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err("The turn was stopped before the questions were answered.".to_string());
        }
        let (registered, mut rx) = self.broker.register(&self.dot_id, &self.thread_id, batch);
        let batch_id = registered.id.clone();
        let deadline = Instant::now() + self.timeout;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                self.broker.cancel_pending(&batch_id);
                return Err("The turn was stopped while waiting for answers.".to_string());
            }
            match rx.try_recv() {
                Ok(resp) => return Ok(resp),
                Err(oneshot::error::TryRecvError::Closed) => {
                    self.broker.cancel_pending(&batch_id);
                    return Err("Question batch was closed before an answer arrived.".to_string());
                }
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
            if Instant::now() >= deadline {
                self.broker.cancel_pending(&batch_id);
                return Err("Timed out waiting for your answers.".to_string());
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

// ------------------------------------------------------------------------------------------------
// HTTP routes: GET /api/questions, POST /api/questions/{id}/answer
// ------------------------------------------------------------------------------------------------

#[derive(Clone)]
struct QuestionsState {
    cfg: Arc<EvaConfig>,
    broker: Arc<QuestionBroker>,
}

#[derive(Debug, Default, Deserialize)]
struct QuestionsQuery {
    #[serde(default)]
    dot_id: Option<String>,
    #[serde(default)]
    thread_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct AnswerBatchInput {
    #[serde(default)]
    cancelled: bool,
    #[serde(default)]
    answers: Vec<QuestionAnswer>,
}

fn check_owner(cfg: &EvaConfig, headers: &HeaderMap) -> Result<String, Response> {
    let allowed = &cfg.server.cf_access_allowed_emails;
    if allowed.is_empty() {
        return Ok("local-owner".into());
    }
    let email = headers
        .get("cf-access-authenticated-user-email")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .unwrap_or("");
    if !email.is_empty() && allowed.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        Ok(email.to_string())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "error": "Cloudflare Zero Trust Access header missing or email not allowlisted",
                "code": "forbidden"
            })),
        )
            .into_response())
    }
}

async fn api_list_questions(
    State(st): State<QuestionsState>,
    headers: HeaderMap,
    Query(q): Query<QuestionsQuery>,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    let batches = st
        .broker
        .list_pending(q.dot_id.as_deref(), q.thread_id.as_deref());
    Json(json!({ "batches": batches })).into_response()
}

async fn api_answer_question(
    State(st): State<QuestionsState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(body): Json<AnswerBatchInput>,
) -> Response {
    if let Err(resp) = check_owner(&st.cfg, &headers) {
        return resp;
    }
    match st.broker.answer(&id, body.cancelled, body.answers) {
        Ok(resp) => Json(json!({
            "ok": true,
            "batch_id": resp.batch_id,
        }))
        .into_response(),
        Err(msg) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": msg, "code": "not_found" })),
        )
            .into_response(),
    }
}

/// Mount `/api/questions` and `/api/questions/{id}/answer`.
pub fn routes<S: Clone + Send + Sync + 'static>(
    cfg: Arc<EvaConfig>,
    broker: Arc<QuestionBroker>,
) -> Router<S> {
    Router::new()
        .route("/api/questions", get(api_list_questions))
        .route("/api/questions/{id}/answer", post(api_answer_question))
        .with_state(QuestionsState { cfg, broker })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_harness::{QuestionItem, QuestionOption};

    fn sample_batch(id: &str, title: &str) -> QuestionBatch {
        QuestionBatch {
            id: id.to_string(),
            title: Some(title.to_string()),
            intro: Some("Please choose.".to_string()),
            questions: vec![QuestionItem {
                id: "q1".to_string(),
                header: Some("Scope".to_string()),
                prompt: "Which target?".to_string(),
                options: vec![
                    QuestionOption {
                        id: "a".to_string(),
                        label: "Option A".to_string(),
                        description: Some("Fast".to_string()),
                        recommended: true,
                    },
                    QuestionOption {
                        id: "b".to_string(),
                        label: "Option B".to_string(),
                        description: None,
                        recommended: false,
                    },
                ],
                multi_select: false,
                allow_other: true,
                placeholder: None,
            }],
        }
    }

    #[tokio::test]
    async fn broker_handles_multiple_concurrent_and_sequential_batches_without_collision() {
        let broker = Arc::new(QuestionBroker::new());
        let mut rx_ev = broker.subscribe();

        let (b1, w1) = broker.register("eva", "t1", sample_batch("same-id", "First"));
        let (b2, w2) = broker.register("eva", "t1", sample_batch("same-id", "Second"));
        assert_ne!(b1.id, b2.id, "duplicate batch IDs must be disambiguated");
        assert_eq!(broker.pending_threads(), vec![json!({"dot_id":"eva","thread_id":"t1","count":2})]);

        let pending = broker.list_pending(Some("eva"), Some("t1"));
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].id, b1.id);
        assert_eq!(pending[1].id, b2.id);

        // Answer second batch first, then first batch.
        broker
            .answer(
                &b2.id,
                false,
                vec![QuestionAnswer {
                    question_id: "q1".into(),
                    selected: vec!["b".into()],
                    custom_text: None,
                }],
            )
            .unwrap();
        let r2 = w2.await.unwrap();
        assert_eq!(r2.batch_id, b2.id);
        assert_eq!(r2.answers[0].selected, vec!["b"]);
        assert_eq!(broker.list_pending(Some("eva"), Some("t1")).len(), 1);
        assert_eq!(broker.pending_threads(), vec![json!({"dot_id":"eva","thread_id":"t1","count":1})]);

        broker
            .answer(
                &b1.id,
                false,
                vec![QuestionAnswer {
                    question_id: "q1".into(),
                    selected: vec!["a".into()],
                    custom_text: Some("extra".into()),
                }],
            )
            .unwrap();
        let r1 = w1.await.unwrap();
        assert_eq!(r1.batch_id, b1.id);
        assert_eq!(r1.answers[0].custom_text.as_deref(), Some("extra"));
        assert!(broker.list_pending(Some("eva"), Some("t1")).is_empty());
        assert_eq!(broker.list_completed(Some("eva"), Some("t1")).len(), 2);

        // Verify broadcast delivered both pending events.
        let mut seen_pending = 0;
        while let Ok(ev) = rx_ev.try_recv() {
            if matches!(ev, BrokerEvent::QuestionsPending { .. }) {
                seen_pending += 1;
            }
        }
        assert_eq!(seen_pending, 2);
    }

    #[tokio::test]
    async fn question_routes_list_and_answer_resolve_gate() {
        let broker = Arc::new(QuestionBroker::new());
        let app: Router = routes(Arc::new(EvaConfig::default()), Arc::clone(&broker));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let cancel = Arc::new(AtomicBool::new(false));
        let gate = broker.make_gate(
            "eva".into(),
            "thread-1".into(),
            cancel,
            Duration::from_secs(10),
        );
        let batch = sample_batch("batch-http", "Clarify");
        let gate_handle = tokio::task::spawn_blocking(move || gate.ask_blocking(batch));

        // Poll GET /api/questions until the batch appears.
        let base_poll = base.clone();
        let batch_id = tokio::task::spawn_blocking(move || {
            for _ in 0..40 {
                let v: serde_json::Value = ureq::get(&format!("{base_poll}/api/questions?dot_id=eva&thread_id=thread-1"))
                    .call()
                    .unwrap()
                    .into_json()
                    .unwrap();
                if let Some(first) = v["batches"].as_array().and_then(|a| a.first()) {
                    return first["id"].as_str().unwrap().to_string();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("batch never appeared");
        })
        .await
        .unwrap();

        let answer_resp: serde_json::Value = tokio::task::spawn_blocking(move || {
            ureq::post(&format!("{base}/api/questions/{batch_id}/answer"))
                .send_json(json!({
                    "cancelled": false,
                    "answers": [{
                        "question_id": "q1",
                        "selected": ["a"],
                        "custom_text": null
                    }]
                }))
                .unwrap()
                .into_json()
                .unwrap()
        })
        .await
        .unwrap();
        assert_eq!(answer_resp["ok"], true);

        let gate_res = gate_handle.await.unwrap().unwrap();
        assert!(!gate_res.cancelled);
        assert_eq!(gate_res.answers[0].selected, vec!["a"]);
    }
}
