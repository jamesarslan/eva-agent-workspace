//! What a running answer has shown so far. A page that was reloaded, or that looked at another
//! chat for a while, picks the same answer up again from here. Nothing is kept once the answer
//! is finished: from then on the saved conversation is the only copy.
use crate::{activity, check_cf_access, sse_event, AppState, ThreadQuery, CHAT_STREAM_PING};
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{sse::Sse, IntoResponse, Response},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex, MutexGuard, OnceLock},
};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub(crate) mod steer;

type Event = axum::response::sse::Event;
type Key = (String, String);

/// Events in the order a page needs them. Keep one update per step and per helper,
/// the current overall status, and all the answer text in one piece.
#[derive(Default)]
struct Shown {
    started: Value,
    text: String,
    /// How much of the text belongs to answers that are over. The rest goes when the last one
    /// starts again.
    sure: usize,
    latest: Vec<(&'static str, Value)>,
    pages: Vec<UnboundedSender<Event>>,
    steering: Option<steer::Inbox>,
    finished: bool,
}

fn registry() -> MutexGuard<'static, HashMap<Key, Arc<Mutex<Shown>>>> {
    static R: OnceLock<Mutex<HashMap<Key, Arc<Mutex<Shown>>>>> = OnceLock::new();
    R.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

fn open(shown: &Mutex<Shown>) -> MutexGuard<'_, Shown> {
    shown.lock().unwrap_or_else(|p| p.into_inner())
}

/// The event channel of one turn. It writes to the page that asked, and from [`Feed::start`] on
/// also to the pages that joined later. The page that asked keeps a channel of its own, so code
/// that must notice when that page is gone still can.
#[derive(Clone)]
pub(crate) struct Feed {
    asked: UnboundedSender<Event>,
    key: Key,
    live: Arc<OnceLock<Arc<Mutex<Shown>>>>,
}

impl Feed {
    pub(crate) fn new(asked: UnboundedSender<Event>, dot: &str, thread: &str) -> Self {
        Self { asked, key: (dot.into(), thread.into()), live: Default::default() }
    }

    /// Call once the question is saved. A rejected question must not replace the running one.
    pub(crate) fn start(&self, turn_id: &str, question: Option<i64>) {
        let started = json!({ "turn_id": turn_id, "message_id": question });
        let shown = Arc::new(Mutex::new(Shown { started: started.clone(), ..Shown::default() }));
        if self.live.set(Arc::clone(&shown)).is_ok() {
            registry().insert(self.key.clone(), shown);
            let _ = self.asked.send(sse_event("started", &started));
        }
    }

    pub(crate) fn started(&self) -> bool {
        self.live.get().is_some()
    }

    pub(crate) fn send(&self, name: &'static str, payload: Value) {
        if let Some(live) = self.live.get() {
            let mut shown = open(live);
            shown.pages.retain(|page| page.send(sse_event(name, &payload)).is_ok());
            match (name, payload["delta"].as_str()) {
                ("delta", Some(text)) => shown.text.push_str(text),
                // Whoever joins later never saw the text that does not count.
                ("again", _) => {
                    let sure = shown.sure;
                    shown.text.truncate(sure);
                }
                ("status", _) => {
                    // A worker update replaces the overall status and that worker's
                    // previous state. Never replay a superseded approval request.
                    // Put the current status last even if an older worker just finished.
                    let worker = payload["worker_id"].as_u64();
                    shown.latest.retain(|(kind, old)| {
                        *kind != "status" || old["worker_id"].as_u64().is_some_and(|id| Some(id) != worker)
                    });
                    shown.latest.push((name, payload.clone()));
                }
                _ => {
                    if name == "step" {
                        shown.sure = shown.text.len();
                    }
                    // Each step stays, in its newest state.
                    let same = |old: &(&'static str, Value)| old.0 == name && (name != "step" || old.1["id"] == payload["id"]);
                    match shown.latest.iter_mut().find(|old| same(old)) {
                        Some(slot) => slot.1 = payload.clone(),
                        None => shown.latest.push((name, payload.clone())),
                    }
                }
            }
        }
        let _ = self.asked.send(sse_event(name, &payload));
    }

    /// The last event of the turn.
    pub(crate) fn finish(&self, name: &'static str, payload: Value) {
        if let Some(live) = self.live.get() {
            let mut all = registry();
            if all.get(&self.key).is_some_and(|current| Arc::ptr_eq(current, live)) {
                all.remove(&self.key);
            }
            drop(all);
            let mut shown = open(live);
            shown.finished = true;
            for page in shown.pages.drain(..) {
                let _ = page.send(sse_event(name, &payload));
            }
        }
        let _ = self.asked.send(sse_event(name, &payload));
    }
}

/// What the running answer of a chat has said so far, or the step it is at.
pub(crate) fn so_far(dot: &str, thread: &str) -> Option<String> {
    let live = registry().get(&(dot.to_owned(), thread.to_owned())).cloned()?;
    let shown = open(&live);
    if !shown.text.trim().is_empty() {
        return Some(shown.text.clone());
    }
    let step = shown.latest.iter().find(|(name, _)| *name == "activity")?;
    step.1["step"].as_str().map(str::to_string)
}

/// Everything shown so far, then what follows, without a gap or a repeat between the two.
fn join(dot: &str, thread: &str) -> Option<UnboundedReceiver<Event>> {
    let live = registry().get(&(dot.to_owned(), thread.to_owned())).cloned()?;
    let mut shown = open(&live);
    if shown.finished {
        return None;
    }
    let (page, events) = unbounded_channel();
    let _ = page.send(sse_event("started", &shown.started));
    for (name, payload) in &shown.latest {
        let _ = page.send(sse_event(name, payload));
    }
    if !shown.text.is_empty() {
        let _ = page.send(sse_event("delta", &json!({ "delta": shown.text, "text": shown.text })));
    }
    shown.pages.push(page);
    Some(events)
}

pub(crate) fn stream(events: UnboundedReceiver<Event>) -> Response {
    let stream = futures_util::stream::unfold(events, |mut events| async move {
        events.recv().await.map(|ev| (Ok::<Event, Infallible>(ev), events))
    });
    (
        [("x-accel-buffering", "no")],
        Sse::new(stream).keep_alive(crate::chat_stream_keep_alive(CHAT_STREAM_PING)),
    )
        .into_response()
}

/// `GET /api/dots/{id}/chat/live?thread_id=`: join the answer this chat is writing now. With
/// nothing running it sends one `idle` event; the saved messages then have the outcome.
pub(crate) async fn follow(
    State(st): State<AppState>,
    headers: HeaderMap,
    Path(dot): Path<String>,
    Query(q): Query<ThreadQuery>,
) -> Response {
    if let Err(e) = check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    stream(join(&dot, &q.thread_id).unwrap_or_else(|| {
        let (page, events) = unbounded_channel();
        let running = activity::running_threads(&dot).contains(&q.thread_id);
        let _ = page.send(sse_event("idle", &json!({ "running": running })));
        events
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn text(mut events: UnboundedReceiver<Event>) -> String {
        events.close();
        let mut out = String::new();
        while let Some(event) = events.recv().await {
            out.push_str(&format!("{event:?}\n"));
        }
        out
    }

    #[tokio::test]
    async fn a_page_that_joins_gets_all_text_once_and_the_last_event() {
        let (tx, asked) = unbounded_channel();
        let feed = Feed::new(tx, "eva", "live-once");
        feed.send("status", json!({ "text": "Starting" }));
        assert!(join("eva", "live-once").is_none(), "an unsaved question is not running");
        feed.start("t1", Some(7));
        feed.send("status", json!({ "text": "Reading" }));
        feed.send("status", json!({ "text": "Writing" }));
        for (id, state) in [("a", "running"), ("b", "running"), ("a", "done")] {
            feed.send("step", json!({ "id": id, "state": state }));
        }
        feed.send("delta", json!({ "delta": "half a sen" }));
        feed.send("again", json!({ "try": 2 }));
        feed.send("delta", json!({ "delta": "one " }));
        feed.send("delta", json!({ "delta": "two " }));
        let page = join("eva", "live-once").unwrap();
        feed.send("delta", json!({ "delta": "three" }));
        feed.finish("reply", json!({ "reply": {} }));
        assert!(join("eva", "live-once").is_none());

        let seen = text(page).await;
        assert!(seen.find(r#"\"done\""#) < seen.find(r#"\"b\""#), "both steps, in their order: {seen}");
        for (piece, times) in [("half a", 0), ("event: again", 0), ("event: step", 2), ("one two ", 2), ("three", 1), ("Writing", 1), ("Reading", 0), ("event: reply", 1), ("t1", 1)] {
            assert_eq!(seen.matches(piece).count(), times, "{piece}: {seen}");
        }
        let first = text(asked).await;
        assert!(first.contains("Starting") && first.contains("Reading") && first.contains("three"));
    }

    #[tokio::test]
    async fn a_rejoined_chat_keeps_each_helper_and_only_the_current_question() {
        let (tx, _) = unbounded_channel();
        let feed = Feed::new(tx, "demo", "team");
        feed.start("first", None);
        let status = |stage, text| feed.send("status", crate::sse_status_payload(stage, text, None));
        status("approval", "Old question");
        status("worker", "Worker 1 started");
        status("worker", "Worker 2 started");
        status("worker", "Worker 1 reached the step limit");
        let interim = text(join("demo", "team").unwrap()).await;
        assert!(interim.find("Worker 2 started").unwrap() < interim.find("Worker 1 reached").unwrap());
        assert!(interim.contains("incomplete") && !interim.contains("Old question"));
        status("worker", "Worker 2 finished");
        status("approval", "New question");
        let after = join("demo", "team").unwrap();
        feed.finish("reply", json!({}));
        let seen = text(after).await;
        assert_eq!(seen.matches("event: status").count(), 3);
        assert_eq!(seen.matches("Worker 1 reached").count(), 1);
        assert!(seen.find("Worker 2 finished").unwrap() < seen.find("New question").unwrap());
        assert!(!seen.contains("Worker 2 started") && !seen.contains("Old question"));
        let (tx, _) = unbounded_channel();
        let next = Feed::new(tx, "demo", "team");
        next.start("next", None);
        next.send("status", crate::sse_status_payload("worker", "Worker 1 started", None));
        let again = join("demo", "team").unwrap();
        next.finish("reply", json!({}));
        let fresh = text(again).await;
        assert!(fresh.contains("Worker 1 started"));
        assert!(!fresh.contains("Worker 2") && !fresh.contains("incomplete"));
    }

    #[tokio::test]
    async fn a_rejected_question_leaves_the_running_answer_alone() {
        let (tx, _asked) = unbounded_channel();
        let running = Feed::new(tx, "eva", "live-two");
        running.start("t1", None);
        running.send("delta", json!({ "delta": "still here" }));
        let (tx, _other) = unbounded_channel();
        let rejected = Feed::new(tx, "eva", "live-two");
        rejected.finish("error", json!({ "error": "no" }));
        let page = join("eva", "live-two").unwrap();
        assert!(text(page).await.contains("still here"));

        // A newer turn takes the place. The older one cannot remove it when it ends late.
        let (tx, _third) = unbounded_channel();
        let newer = Feed::new(tx, "eva", "live-two");
        newer.start("t2", None);
        running.finish("reply", json!({}));
        assert!(text(join("eva", "live-two").unwrap()).await.contains("t2"));
        newer.finish("reply", json!({}));
        assert!(join("eva", "live-two").is_none());
    }
}
