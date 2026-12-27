//! What Chrome reports on its own: tabs, loading, page errors, questions and
//! live pictures. The latest state is kept here. Nothing is written to disk.
use super::{pipe::Sender, Job, Sink, HEIGHT, WIDTH};
use serde_json::{json, Value};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// The shortest time between two live pictures, normal and sharp.
const PACE: Duration = Duration::from_millis(40);
const PACE_SHARP: Duration = Duration::from_millis(66);
/// How much of a page's own question is shown.
const MAX_MESSAGE: usize = 400;
/// Characters of a question that a yes can answer.
const MAX_QUESTION: usize = 4_000;

/// Something the browser has to act on between two requests.
pub(super) enum Event {
    /// The current page opened this tab.
    Opened(String),
    /// The current tab closed itself.
    Gone,
    /// The current page could not be loaded and shows Chrome's error page.
    Failed,
    /// The current page finished loading. Chrome does not report its title.
    Loaded,
    /// The current page looks different. Its title may be new as well.
    Painted,
}

#[derive(Default)]
pub(super) struct Seen {
    targets: Vec<Value>,
    pub context: Option<String>,
    pub target: String,
    pub session: String,
    /// The main frame of the current tab.
    pub frame: String,
    /// The request for an address nobody has answered yet.
    navigation: u64,
    asked: String,
    /// An address was asked for and its page has not begun.
    pub opening: bool,
    pub loading: bool,
    /// Identifies the document the current tab shows.
    pub document: String,
    /// A question that blocks the page until somebody answers.
    pub dialog: Option<Value>,
    /// The last notice the page showed. It was closed at once.
    pub said: String,
    /// Why the page could not be shown: Chrome's code and the address.
    pub problem: Option<(String, String)>,
    /// Somebody is looking. True asks for sharp pictures.
    cast: Option<bool>,
    /// The next picture goes out even when it equals the last one.
    restarted: bool,
    picture: Option<(u64, String)>,
    /// A picture came since the titles were read.
    pub painted: bool,
    changed: bool,
    closed: bool,
}

/// What a page asks in a window of its own. `cut` says that its end is missing.
fn question(kind: &str, message: &str, value: &str) -> Value {
    let mut asked = json!({"kind":kind,"text":line(message, MAX_QUESTION),"value":line(value, MAX_MESSAGE)});
    if line(message, usize::MAX).chars().count() > MAX_QUESTION {
        asked["cut"] = json!(true);
    }
    asked
}

/// Page text on one line, without characters that could hide or reorder it.
fn line(text: &str, max: usize) -> String {
    let plain: String = text
        .chars()
        .map(|c| if c.is_control() || super::hidden(c) { ' ' } else { c })
        .collect();
    let words: Vec<_> = plain.split_whitespace().collect();
    words.join(" ").chars().take(max).collect()
}

impl Seen {
    /// The tabs a person can use: web pages of this browser only.
    pub fn tabs(&self) -> Vec<&Value> {
        let usable = |t: &&Value| {
            let url = t["url"].as_str().unwrap_or("");
            t["type"] == "page"
                && self
                    .context
                    .as_ref()
                    .is_none_or(|id| t["browserContextId"] == *id)
                && (matches!(url, "" | "about:blank")
                    || url.starts_with("https://")
                    || url.starts_with("http://"))
        };
        self.targets.iter().filter(usable).collect()
    }
    /// Every tab keeps its place, and a new one comes last. Google Chrome names the newest first, its
    /// small browser the oldest, and the order can change when a page opens.
    pub fn set_targets(&mut self, mut targets: Vec<Value>) {
        let place = |t: &Value| self.targets.iter().position(|old| old["targetId"] == t["targetId"]);
        targets.sort_by_cached_key(|t| place(t).unwrap_or(usize::MAX));
        self.changed |= self.targets != targets;
        self.targets = targets;
    }
    pub fn label(&self, t: &Value) -> Value {
        let origin = url::Url::parse(t["url"].as_str().unwrap_or(""))
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        json!({"title":line(t["title"].as_str().unwrap_or(""), 128),"site":origin,
            "id":t["targetId"],"active":t["targetId"]==self.target})
    }
    /// The full addresses of the open pages, the one in front first.
    pub fn addresses(&self) -> Vec<&str> {
        let mut tabs = self.tabs();
        tabs.sort_by_key(|t| t["targetId"] != self.target);
        tabs.iter().filter_map(|t| t["url"].as_str()).filter(|url| url.starts_with("http")).collect()
    }
    /// The current tab without its full address.
    pub fn page(&self) -> Value {
        let tabs = self.tabs();
        let tab = tabs.iter().find(|t| t["targetId"] == self.target);
        tab.map_or(Value::Null, |t| self.label(t))
    }
    /// What the viewer sees around the picture. The full address in `url` is
    /// for the person only; the daemon removes it from an agent's answers.
    pub fn info(&self) -> Value {
        let tabs = self.tabs();
        let url = tabs
            .iter()
            .find(|t| t["targetId"] == self.target)
            .and_then(|t| t["url"].as_str())
            .filter(|url| *url != "about:blank");
        let mut out = json!({"tabs":tabs.iter().take(32).map(|t| self.label(t)).collect::<Vec<_>>(),
            "url":url.unwrap_or(""),"loading":self.loading || self.opening,
            "temporary":self.context.is_some()});
        if let Some((code, url)) = &self.problem {
            let url = url::Url::parse(url).ok();
            let own = super::kept_out().is_some_and(|port| url.as_ref().and_then(url::Url::port) == Some(port));
            out["problem"] = json!({"code":if own && code == "name" { "own" } else { code },
                "host":url.as_ref().and_then(url::Url::host_str).unwrap_or("")});
        }
        if let Some(dialog) = &self.dialog {
            out["dialog"] = dialog.clone();
        }
        if !self.said.is_empty() {
            out["said"] = json!(self.said);
        }
        out
    }
    /// Forget the page of the tab that was shown before.
    pub fn switch(&mut self, target: &str, session: &str, frame: &str) {
        self.target = target.into();
        self.session = session.into();
        self.frame = frame.into();
        (self.opening, self.loading, self.navigation) = (false, false, 0);
        (self.dialog, self.problem, self.picture) = (None, None, None);
        self.document = session.into();
        self.said.clear();
        self.changed = true;
    }
    pub fn cast(&self) -> Option<bool> {
        self.cast
    }
    pub fn set_cast(&mut self, cast: Option<bool>) {
        self.cast = cast;
        self.picture = None;
        self.restarted = true;
    }
    pub fn asked_for(&mut self, navigation: u64, url: &str) {
        self.opening = true;
        self.navigation = navigation;
        self.asked = url.into();
        self.problem = None;
        self.said.clear();
        self.changed = true;
    }
}

pub(super) struct Watch {
    seen: Mutex<Seen>,
    wake: Condvar,
}
impl Watch {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::default(),
            wake: Condvar::new(),
        })
    }
    pub fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// Change the state and tell the viewer about it.
    pub fn set(&self, change: impl FnOnce(&mut Seen)) {
        self.update(|seen| {
            change(seen);
            seen.changed = true;
        });
    }
    /// Change the state. The viewer hears of it only when it is marked so.
    pub fn update(&self, change: impl FnOnce(&mut Seen)) {
        change(&mut self.seen());
        self.wake.notify_all();
    }
    pub fn close(&self) {
        self.set(|seen| seen.closed = true);
    }

    /// Take in one message from Chrome.
    pub fn note(&self, message: &mut Value, sender: &Sender, jobs: &mpsc::Sender<Job>) {
        let mut seen = self.seen();
        let send = |event| {
            let _ = jobs.send(Job::Page(event));
        };
        if let Some(id) = message["id"].as_u64() {
            if id != seen.navigation {
                return;
            }
            seen.navigation = 0;
            let result = &message["result"];
            let error = result["errorText"].as_str().unwrap_or("");
            // An address that is only another place on the same page, or a
            // file instead of a page, never starts a new document.
            if result["loaderId"].is_null() || !error.is_empty() {
                seen.opening = false;
            }
            // Chrome may name the error before or after its error page begins.
            if !error.is_empty() {
                let url = seen.problem.take().map(|(_, url)| url);
                seen.problem = Some((reason(error).into(), url.unwrap_or_else(|| seen.asked.clone())));
            }
            if result["isDownload"] == true {
                seen.problem = Some(("download".into(), String::new()));
            }
            seen.changed = true;
            self.wake.notify_all();
            return;
        }
        let method = message["method"].as_str().unwrap_or("").to_owned();
        let ours = message["sessionId"] == seen.session.as_str();
        let params = &mut message["params"];
        match method.as_str() {
            "Target.targetCreated" | "Target.targetInfoChanged" => {
                let info = params["targetInfo"].take();
                let known = seen
                    .targets
                    .iter()
                    .position(|t| t["targetId"] == info["targetId"]);
                if let Some(at) = known {
                    if seen.targets[at] == info {
                        return;
                    }
                    seen.targets[at] = info;
                } else {
                    if info["type"] == "page" && info["openerId"] == seen.target.as_str() {
                        send(Event::Opened(
                            info["targetId"].as_str().unwrap_or("").into(),
                        ));
                    }
                    seen.targets.push(info);
                }
            }
            "Target.targetDestroyed" => {
                seen.targets.retain(|t| t["targetId"] != params["targetId"]);
                if params["targetId"] == seen.target.as_str() {
                    send(Event::Gone);
                }
            }
            "Page.screencastFrame" if ours && seen.cast.is_some() => {
                let number = params["sessionId"].as_u64().unwrap_or(0);
                if let Value::String(data) = params["data"].take() {
                    seen.picture = Some((number, data));
                }
                if !std::mem::replace(&mut seen.painted, true) {
                    send(Event::Painted);
                }
                self.wake.notify_all();
                return;
            }
            "Page.frameStartedLoading" if ours && params["frameId"] == seen.frame.as_str() => {
                seen.loading = true;
            }
            "Page.frameStoppedLoading" if ours && params["frameId"] == seen.frame.as_str() => {
                seen.loading = false;
                // Chrome still has to answer for an address that was typed.
                seen.opening &= seen.navigation != 0;
                send(Event::Loaded);
            }
            "Page.navigatedWithinDocument" if ours && params["frameId"] == seen.frame.as_str() => {
                seen.opening = false;
                send(Event::Loaded);
            }
            "Page.frameNavigated" if ours && params["frame"]["parentId"].is_null() => {
                let frame = &params["frame"];
                seen.frame = frame["id"].as_str().unwrap_or("").into();
                seen.document = frame["loaderId"].as_str().unwrap_or("").into();
                seen.opening = false;
                let known = seen.problem.take().map_or(String::new(), |(code, _)| code);
                seen.problem = frame["unreachableUrl"].as_str().map(|url| {
                    if known.is_empty() {
                        send(Event::Failed);
                    }
                    (known, url.into())
                });
            }
            "Page.javascriptDialogOpening" if ours => {
                let message = params["message"].as_str().unwrap_or("");
                let kind = params["type"].as_str().unwrap_or("");
                if matches!(kind, "confirm" | "prompt") {
                    seen.dialog = Some(question(kind, message, params["defaultPrompt"].as_str().unwrap_or("")));
                } else {
                    if kind == "alert" {
                        seen.said = line(message, MAX_MESSAGE);
                    }
                    let _ = sender.post(
                        "Page.handleJavaScriptDialog",
                        json!({"accept":true}),
                        Some(&seen.session),
                    );
                }
            }
            "Page.javascriptDialogClosed" if ours => seen.dialog = None,
            _ => return,
        }
        seen.changed = true;
        self.wake.notify_all();
    }

    /// Hand live pictures and page changes to the viewer until the browser
    /// closes. Chrome sends the next picture only after this one is
    /// confirmed, so a slow connection slows the pictures and nothing else.
    pub fn paint(&self, sender: &Sender, sink: &Sink) {
        let mut last = String::new();
        loop {
            let (page, picture, session, sharp) = {
                let mut seen = self.seen();
                loop {
                    if seen.closed {
                        return;
                    }
                    if seen.cast.is_some() && (seen.changed || seen.picture.is_some()) {
                        break;
                    }
                    seen = self.wake.wait(seen).unwrap_or_else(|e| e.into_inner());
                }
                let page = std::mem::take(&mut seen.changed).then(|| seen.info());
                let sharp = seen.cast == Some(true);
                if std::mem::take(&mut seen.restarted) {
                    last.clear();
                }
                (page, seen.picture.take(), seen.session.clone(), sharp)
            };
            if let Some(mut page) = page {
                page["push"] = json!("page");
                if !sink(page) {
                    return;
                }
            }
            let Some((number, data)) = picture else {
                std::thread::sleep(PACE);
                continue;
            };
            if data != last {
                if !sink(json!({"push":"frame","format":"jpeg","image":data})) {
                    return;
                }
                last = data;
            }
            std::thread::sleep(if sharp { PACE_SHARP } else { PACE });
            let ack = json!({"sessionId":number});
            let _ = sender.post("Page.screencastFrameAck", ack, Some(&session));
        }
    }
}

/// Live pictures at the size of the screen, or twice as sharp.
pub(super) fn screencast(sharp: bool) -> Value {
    let scale = if sharp { 2 } else { 1 };
    json!({"format":"jpeg","quality":if sharp { 70 } else { 78 },
        "maxWidth":scale * u32::from(WIDTH),"maxHeight":scale * u32::from(HEIGHT)})
}

/// Turn Chrome's own error code into one of a few plain reasons.
pub(super) fn reason(code: &str) -> &'static str {
    let has = |part: &str| code.contains(part);
    if has("NAME_NOT_RESOLVED") || has("DNS") {
        "name"
    } else if has("INTERNET_DISCONNECTED") {
        "offline"
    } else if has("REFUSED") {
        "refused"
    } else if has("TIMED_OUT") {
        "timeout"
    } else if has("CERT") || has("SSL") {
        "certificate"
    } else {
        "other"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen() -> Seen {
        let mut seen = Seen {
            context: Some("ours".into()),
            ..Seen::default()
        };
        seen.switch("t1", "s1", "t1");
        for (id, context, url) in [
            ("t1", "ours", "https://example.com/account?key=1"),
            ("t2", "other", "https://example.org/"),
            ("t3", "ours", "chrome://settings/"),
            ("t4", "ours", "about:blank"),
        ] {
            seen.targets.push(json!({"targetId":id,"type":"page","title":"A \u{202e}page",
                "url":url,"browserContextId":context}));
        }
        seen
    }

    #[test]
    fn tabs_show_only_this_browser_and_keep_full_addresses_for_the_person() {
        let seen = seen();
        let info = seen.info();
        assert_eq!(info["tabs"].as_array().unwrap().len(), 2);
        assert_eq!(info["tabs"][0]["site"], "https://example.com");
        assert_eq!(info["tabs"][0]["title"], "A page");
        assert!(!seen.page().to_string().contains("key=1"));
        assert_eq!(info["url"], "https://example.com/account?key=1");
    }

    #[test]
    fn a_question_of_a_page_is_whole_or_says_that_it_is_not() {
        let end = "Delete all files?";
        let long = format!("{}{end}", "Please read this. ".repeat(100));
        let asked = question("confirm", &long, "");
        assert!(asked["text"].as_str().unwrap().ends_with(end) && asked["cut"].is_null(), "{asked}");
        assert_eq!(question("confirm", &long.repeat(3), "")["cut"], true);
    }

    #[test]
    fn a_tab_keeps_its_place_however_the_browser_lists_it() {
        let mut seen = seen();
        let tab = |id: &str| seen.targets.iter().find(|t| t["targetId"] == id).unwrap().clone();
        let (first, second) = (tab("t1"), tab("t4"));
        let mut third = first.clone();
        third["targetId"] = json!("t5");
        let ids = |seen: &Seen| seen.tabs().iter().map(|t| t["targetId"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        seen.set_targets(vec![third.clone(), second.clone(), first.clone()]);
        assert_eq!(ids(&seen), ["t1", "t4", "t5"]);
        seen.changed = false;
        seen.set_targets(vec![first, second.clone(), third.clone()]);
        assert!(!seen.changed);
        seen.set_targets(vec![third, second]);
        assert_eq!(ids(&seen), ["t4", "t5"]);
    }

    #[test]
    fn a_page_error_stays_until_the_next_address() {
        let mut seen = seen();
        seen.problem = Some((reason("DNS_PROBE_FINISHED_NXDOMAIN").into(), "https://example.com/a".into()));
        assert_eq!(seen.info()["problem"], json!({"code":"name","host":"example.com"}));
        seen.asked_for(7, "https://example.com/");
        assert!(seen.info()["problem"].is_null());
        assert_eq!(seen.info()["loading"], true);
    }
}
