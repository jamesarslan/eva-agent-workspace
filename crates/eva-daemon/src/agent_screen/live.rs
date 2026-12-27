//! The live view. The helper pushes pictures and page changes, and each
//! viewer gets only the newest ones. A viewer needs the same direct desktop
//! session as every other screen request, and its stream ends when control
//! changes hands or the screen closes.
use super::{controller::Hub, Control};
use axum::body::{Body, Bytes};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

/// How often a stream checks that it may go on when nothing changes.
const CHECK: Duration = Duration::from_secs(2);
/// Pictures of a Linux desktop are asked for one by one.
const POLL: Duration = Duration::from_millis(120);
const POLL_STILL: Duration = Duration::from_millis(500);

#[derive(Clone, Default)]
struct Now {
    /// Each part counts up when it changes.
    picture: (u64, Option<Arc<str>>),
    page: (u64, Value),
    asking: (u64, Value),
    /// How often the browser was started again.
    restarts: u64,
}

#[derive(Clone)]
pub(super) struct Live {
    now: Arc<watch::Sender<Now>>,
    /// One entry for each open viewer: whether it wants sharp pictures.
    viewers: Arc<Mutex<Vec<bool>>>,
    /// Held while the helper is told, so the last wish is sent last.
    telling: Arc<Mutex<()>>,
}
impl Default for Live {
    fn default() -> Self {
        Self {
            now: Arc::new(watch::Sender::new(Now::default())),
            viewers: Arc::default(),
            telling: Arc::default(),
        }
    }
}
impl Live {
    /// Keep one line the helper sent on its own.
    pub fn take(&self, mut line: Value) {
        self.now.send_modify(|now| {
            if line["push"] == "frame" {
                if let (Some(image), Some("jpeg")) = (line["image"].as_str(), line["format"].as_str()) {
                    now.picture = (now.picture.0 + 1, Some(image.into()));
                }
            } else if line["push"] == "page" {
                let part = |key: &str| line.get_mut(key).map_or(Value::Null, Value::take);
                let [tabs, url, loading, problem, dialog, said] =
                    ["tabs", "url", "loading", "problem", "dialog", "said"].map(part);
                let page = json!({"tabs":tabs,"url":url,"loading":loading == true,
                    "problem":problem_text(&problem),"dialog":dialog,"said":said});
                now.page = (now.page.0 + 1, page);
            }
        });
    }
    pub fn ask(&self, card: Value) {
        self.now.send_if_modified(|now| {
            let changed = now.asking.1 != card;
            if changed {
                now.asking = (now.asking.0 + 1, card);
            }
            changed
        });
    }
    /// Tell everybody who looks that the browser is a new one.
    pub fn restarted(&self) {
        self.now.send_modify(|now| now.restarts += 1);
    }
    /// Let every stream check whether it may go on.
    pub fn wake(&self) {
        self.now.send_modify(|_| ());
    }
    /// Whether pictures are wanted, and how sharp.
    pub fn wanted(&self) -> Option<bool> {
        let viewers = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        (!viewers.is_empty()).then(|| viewers.contains(&true))
    }
}

/// Why a page could not be shown, in words, with the name of the site.
pub(crate) fn problem_text(problem: &Value) -> String {
    let host = problem["host"].as_str().unwrap_or("");
    let name = host.trim_end_matches('.');
    let own = matches!(name, "127.0.0.1" | "localhost" | "[::1]" | "[::ffff:7f00:1]" | "0.0.0.0" | "[::]") || name.ends_with(".localhost");
    let site = if host.is_empty() { "The site" } else { host };
    match problem["code"].as_str() {
        None => String::new(),
        // These names always lead to this computer. Only Eva's own rule stops them.
        Some("name") if own => "An agent's browser cannot open Eva's own address.".into(),
        Some("own") => "An agent's browser cannot open addresses with the port that Eva uses.".into(),
        Some("name") => format!("There is no site called {site}. Check the address."),
        Some("offline") => "This computer has no internet connection.".into(),
        Some("refused") => format!("{site} refused the connection. Check that it is running."),
        Some("timeout") => format!("{site} did not answer in time."),
        Some("certificate") => format!("{site} has no valid security certificate, so the page was not opened."),
        Some("download") => "This address is a file, not a page.".into(),
        Some(_) => format!("{site} could not be opened."),
    }
}

/// One open viewer. Pictures stop when the last one goes away.
struct Seat {
    control: Control,
    sharp: bool,
}
impl Seat {
    fn take(control: Control, sharp: bool) -> Self {
        let live = control.live();
        let before = live.wanted();
        if let Ok(mut viewers) = live.viewers.lock() {
            viewers.push(sharp);
        }
        let seat = Self { control, sharp };
        seat.follow(before);
        seat
    }
    /// Tell the helper when the wish of all viewers together changed.
    fn follow(&self, before: Option<bool>) {
        if self.control.live().wanted() == before {
            return;
        }
        let control = self.control.clone();
        std::thread::spawn(move || {
            let live = control.live().clone();
            let _turn = live.telling.lock();
            let wanted = live.wanted();
            if wanted.is_none() {
                live.now.send_modify(|now| now.picture.1 = None);
            }
            control.cast(wanted);
        });
    }
}
impl Drop for Seat {
    fn drop(&mut self) {
        let live = self.control.live();
        let before = live.wanted();
        if let Ok(mut viewers) = live.viewers.lock() {
            if let Some(at) = viewers.iter().position(|sharp| *sharp == self.sharp) {
                viewers.swap_remove(at);
            }
        }
        self.follow(before);
    }
}

struct Viewer {
    control: Control,
    restarts: u64,
    hub: Hub,
    id: String,
    key: String,
    now: watch::Receiver<Now>,
    sent: (u64, u64, u64),
    started: bool,
    // Pictures are pushed while a seat is taken, and asked for otherwise.
    seat: Option<Seat>,
    frame: String,
    over: bool,
}
impl Viewer {
    /// The next line for this viewer, or None at the end.
    async fn next(&mut self) -> Option<Value> {
        if self.over {
            return None;
        }
        loop {
            let Some((control, _)) = self.hub.viewed(&self.id, &self.key) else {
                self.over = true;
                return Some(json!({"ended":true,"why":self.control.closed_by_itself()}));
            };
            let line = self.news();
            if line.as_object().is_some_and(|fields| !fields.is_empty()) {
                return Some(line);
            }
            if self.seat.is_some() {
                let _ = tokio::time::timeout(CHECK, self.now.changed()).await;
                continue;
            }
            let seen = self.frame.clone();
            let answer = tokio::task::spawn_blocking(move || control.frame(&seen)).await;
            let Ok(Ok(mut frame)) = answer else {
                tokio::time::sleep(POLL_STILL).await;
                continue;
            };
            if frame["unchanged"] == true {
                let _ = tokio::time::timeout(POLL_STILL, self.now.changed()).await;
                continue;
            }
            self.frame = frame["frame_id"].as_str().unwrap_or("").into();
            tokio::time::sleep(POLL).await;
            return Some(json!({"image":frame["image"].take(),"format":frame["format"],
                "tabs":frame["tabs"],"url":frame["url"],"loading":frame["loading"],
                "problem":problem_text(&frame["problem"]),"dialog":frame["dialog"],"said":frame["said"]}));
        }
    }
    /// Everything that changed since the last line.
    fn news(&mut self) -> Value {
        let now = self.now.borrow_and_update();
        let mut line = json!({});
        if self.sent.1 != now.page.0 {
            line = now.page.1.clone();
        }
        if let Some(image) = now.picture.1.as_ref().filter(|_| self.sent.0 != now.picture.0) {
            line["image"] = json!(**image);
            line["format"] = json!("jpeg");
        }
        if self.sent.2 != now.asking.0 || !self.started {
            line["asking"] = now.asking.1.clone();
        }
        if self.restarts != now.restarts {
            self.restarts = now.restarts;
            line["restarted"] = json!(super::explanation("restarted"));
        }
        self.sent = (now.picture.0, now.page.0, now.asking.0);
        self.started = true;
        line
    }
}

pub(super) fn stream(hub: Hub, id: String, key: String, control: Control, live: bool, sharp: bool) -> Response {
    // Twice the pixels only for a browser on this computer.
    let sharp = sharp && control.name.is_empty();
    let now = control.live().now.subscribe();
    let restarts = now.borrow().restarts;
    let viewer = Viewer {
        control: control.clone(),
        restarts,
        hub,
        id,
        key,
        now,
        sent: (0, 0, 0),
        started: false,
        seat: live.then(|| Seat::take(control, sharp)),
        frame: String::new(),
        over: false,
    };
    let lines = futures_util::stream::unfold(viewer, |mut viewer| async move {
        let line = viewer.next().await?;
        Some((Ok::<_, Infallible>(Bytes::from(format!("{line}\n"))), viewer))
    });
    let headers = [
        ("Content-Type", "application/x-ndjson"),
        ("Cache-Control", "no-store"),
        ("X-Accel-Buffering", "no"),
    ];
    (headers, Body::from_stream(lines)).into_response()
}
