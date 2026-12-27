//! A running OMP session beyond its messages: how full its history is, what it cost, whether it
//! plans first, and making the history shorter.
use super::*;
use eva_turns::gauges::{Context, Cost, CostKind, Gauges, Of, Tokens};
use std::sync::atomic::{AtomicBool, Ordering};

const NOT_LIVE: &str = "This session is not running. Resume it first.";
const OMP_ONLY: &str = "This works only in a running OMP session.";
const BUSY: &str = "Wait for the current turn and queue to finish.";
const SHARED: &str = "This session uses a shared model account, which answers only your messages. Start a session with OMP's own sign-in to use this.";
pub(super) const SHORTENING: &str =
    "OMP is making the history shorter. Send your message when it is done.";
/// A long history needs a long summary.
const SHORTEN_TIMEOUT: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub(super) struct OmpLive {
    shortening: AtomicBool,
    /// What the page last heard: the model takes images, and OMP plans before it changes files.
    shown: StdMutex<Option<(bool, bool)>>,
    usage: StdMutex<Option<Value>>,
}

impl LiveWorkSession {
    pub(super) fn shortening(&self) -> bool {
        self.omp.shortening.load(Ordering::Acquire)
    }

    pub(super) fn takes_images(&self) -> bool {
        self.omp.shown.lock().ok().and_then(|s| *s).is_some_and(|(images, _)| images)
    }

    /// Tell the page about images and planning when one of them changed.
    pub(super) fn note_omp_state(&self, state: &Value) {
        let images = state["model"]["input"].as_array().is_some_and(|kinds| kinds.iter().any(|k| k == "image"));
        let planning = state["planModeEnabled"] == true;
        let Ok(mut shown) = self.omp.shown.lock() else { return };
        if shown.replace((images, planning)) != Some((images, planning)) {
            self.append_event("status", json!({"state":"omp_state", "images":images, "planning":planning}));
        }
    }

    /// What a page that opens now needs, even when the events about it are far back.
    fn omp_now(&self) -> Option<Value> {
        let (images, planning) = (*self.omp.shown.lock().ok()?)?;
        let usage = self.omp.usage.lock().ok()?.clone();
        Some(json!({"images":images, "planning":planning, "usage":usage}))
    }

    /// A line of OMP's says that the history is shorter now, or that this did not work.
    pub(super) fn shortened(&self) {
        self.omp.shortening.store(false, Ordering::Release);
    }
}

fn usage(stats: &Value) -> Option<Value> {
    let context = &stats["contextUsage"];
    let tokens = &stats["tokens"];
    tokens.is_object().then(|| {
        json!({
            "state": "omp_usage",
            "context": {"tokens":context["tokens"].as_u64(), "window":context["contextWindow"].as_u64(),
                "percent":context["percent"].as_f64()},
            "tokens": {"input":tokens["input"].as_u64(), "output":tokens["output"].as_u64(),
                "cache_read":tokens["cacheRead"].as_u64()},
            "cost": stats["cost"].as_f64(),
        })
    })
}

/// The same numbers as [`usage`] gave, for the status line. What OMP does not say is missing.
fn gauges(usage: &Value) -> Gauges {
    let (context, tokens) = (&usage["context"], &usage["tokens"]);
    let number = |value: &Value| value.as_u64().unwrap_or(0);
    Gauges {
        context: context["tokens"].as_u64().zip(context["window"].as_u64().filter(|window| *window > 0)).map(|(used, window)| Context {
            used,
            room: window,
            window,
            about: false,
            of: Of::Window,
        }),
        tokens: Tokens {
            read: number(&tokens["input"]),
            reused: number(&tokens["cache_read"]),
            written: number(&tokens["output"]),
            requests: 0,
        },
        // OMP says 0 for a model whose price it does not know.
        cost: usage["cost"].as_f64().filter(|dollars| *dollars > 0.0).map(|dollars| Cost { kind: CostKind::About, dollars }),
        ..Gauges::default()
    }
}

impl LiveWorkSession {
    /// The numbers that an agent of `acp_agents` tells. All of them are totals of its conversation.
    pub(super) fn note_agent_usage(&self, said: &eva_acp::Usage) {
        let share = (said.size > 0).then(|| said.used as f64 * 100.0 / said.size as f64);
        // Another currency than the one that the page shows is said in words.
        let (dollars, other) = match &said.cost {
            Some((amount, currency)) if currency.is_empty() || currency.eq_ignore_ascii_case("USD") => (Some(*amount), None),
            Some((amount, currency)) => (None, Some(crate::acp_agents::chat::money(*amount, currency))),
            None => (None, None),
        };
        let line = json!({
            "state": "omp_usage",
            "context": {"tokens": said.used, "window": Some(said.size).filter(|size| *size > 0), "percent": share},
            "tokens": {}, "cost": dollars, "cost_text": other,
        });
        let Ok(mut last) = self.omp.usage.lock() else { return };
        if last.replace(line.clone()).as_ref() != Some(&line) {
            drop(last);
            self.append_event("status", line);
        }
    }
}

/// Ask OMP for its numbers. This runs beside the session, so a slow answer never holds a turn.
pub(super) fn refresh(live: &Arc<LiveWorkSession>, client: &Arc<OmpRpcClient>) {
    let (live, client) = (Arc::clone(live), Arc::clone(client));
    tokio::spawn(async move {
        let stats = client.call("get_session_stats", json!({}), None).await;
        let state = client.get_state().await;
        if !live.is_live() {
            return;
        }
        if let Some(line) = stats.ok().as_ref().and_then(usage) {
            if let Ok(mut last) = live.omp.usage.lock() {
                *last = Some(line.clone());
            }
            live.append_event("status", line);
        }
        if let Ok(state) = state {
            live.note_omp_state(&state);
        }
    });
}

impl LiveWorkSession {
    fn gauges(&self) -> Gauges {
        match self.harness {
            HarnessKind::Eva => self.numbers.now(),
            HarnessKind::Omp | HarnessKind::Acp(_) => self.omp.usage.lock().ok().and_then(|usage| usage.as_ref().map(gauges)).unwrap_or_default(),
            _ => Gauges::default(),
        }
    }
}

impl WorkSessionManager {
    /// The numbers of a session for the status line. Those of other programs are gone when the
    /// session is over.
    pub(crate) fn gauges(&self, id: &str) -> Result<Gauges, WorkSessionError> {
        match self.live_handle(id) {
            Some(live) => Ok(live.gauges()),
            None => self.get_session(id).map(|row| {
                let numbers = eva_turns::LiveMeter::default();
                if row.harness == "eva" {
                    crate::agent_usage::resume(&self.db, &crate::agent_usage::work_name(id), &numbers);
                }
                numbers.now()
            }),
        }
    }

    pub(crate) fn omp_now(&self, id: &str) -> Option<Value> {
        self.live_handle(id)?.omp_now()
    }

    pub(super) async fn omp_session(
        &self,
        id: &str,
    ) -> Result<(Arc<LiveWorkSession>, Arc<OmpRpcClient>), WorkSessionError> {
        let live = self
            .live_handle(id)
            .ok_or_else(|| WorkSessionError::conflict("session_not_live", NOT_LIVE))?;
        let client = match live.driver.lock().await.as_ref() {
            Some(DriverControl::Omp(client)) => Arc::clone(client),
            _ => return Err(WorkSessionError::conflict("omp_only", OMP_ONLY)),
        };
        Ok((live, client))
    }

    /// Let OMP replace the older part of the conversation with a summary. It works on, and the
    /// session's events say when it is done.
    pub(crate) async fn shorten_history(&self, actor: &str, id: &str) -> Result<WorkSession, WorkSessionError> {
        self.shorten_history_with(actor, id, None).await
    }

    pub(crate) async fn shorten_history_with(&self, actor: &str, id: &str, focus: Option<String>) -> Result<WorkSession, WorkSessionError> {
        let (live, client) = self.omp_session(id).await?;
        if !live.model_connection.is_empty() {
            return Err(WorkSessionError::conflict("omp_only", SHARED));
        }
        {
            let _driver = live.driver.lock().await;
            live_model::before_prompt(&live, &client)
                .await
                .map_err(|m| WorkSessionError::conflict("model_unavailable", m))?;
            let mut g = live.inner.lock().unwrap_or_else(|p| p.into_inner());
            if g.status != "idle" || g.running_turn || !g.queue.is_empty() {
                return Err(WorkSessionError::conflict("session_busy", BUSY));
            }
            live.wrote(&mut g, actor);
            live.omp.shortening.store(true, Ordering::Release);
            live.apply_status(&mut g, "running", Some("Shortening the history"), None);
        }
        self.db.append_audit(actor, "work_session_shorten", &format!("session={id}"));
        tokio::spawn(async move {
            let params = match focus.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
                Some(words) => json!({"customInstructions": words}),
                None => json!({}),
            };
            let result = client.call("compact", params, Some(SHORTEN_TIMEOUT)).await;
            // OMP's own line normally ends this. An older OMP sends none.
            for _ in 0..20 {
                if !live.shortening() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if live.shortening() {
                live.shortened();
                let (tone, text) = match result {
                    Ok(_) => ("info", "The history is shorter now."),
                    Err(_) => ("warn", "OMP did not make the history shorter. Nothing was lost."),
                };
                live.append_event("status", json!({"state":tone, "text":text}));
                refresh(&live, &client);
            }
            if let Ok(mut g) = live.inner.lock() {
                g.running_turn = false;
            }
            live.refresh_status_from_pending();
        });
        self.get_session(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_keeps_numbers_only() {
        let line = usage(&json!({"sessionFile":"/home/user/x.jsonl", "cost":0.25,
            "tokens":{"input":900,"output":40,"cacheRead":100},
            "contextUsage":{"tokens":1000,"contextWindow":4000,"percent":25.0}})).unwrap();
        assert_eq!(line["context"], json!({"tokens":1000,"window":4000,"percent":25.0}));
        assert_eq!(line["cost"], 0.25);
        assert!(!line.to_string().contains("/home/user"));
        assert!(usage(&json!({"error":"old"})).is_none());
    }
}
