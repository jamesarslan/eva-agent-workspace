//! A Work session on the terminal: follow it, answer what it asks, and send it messages.

use super::{
    attach_command, bool_of, extract_session_obj, map_work_error, next_submission_id, session_path,
    str_of, AttachCommand, WorkApi,
};
use crate::asking_off::Asking;
use crate::chat::api::{encode, Refusal, LOOK_AT_ASKING};
use crate::chat::details::{change_in, Details, ONLY_ITS_LINE};
use crate::chat::facts::Facts;
use crate::chat::place::Place;
use crate::chat::commands::eva::{Of, Through};
use crate::chat::commands::shared::{Asks, Modes, Spot, Then};
use crate::chat::commands::{commands_in_work, Surface};
use crate::chat::helper::{upload, ChatHelper, Here, To};
use crate::chat::turn::{say_stopped, watch, Next, TurnEvent, Worker};
use crate::chat::{converse, show_message, Side};
use crate::daemon_client::DaemonError;
use eva_turns::Gauges;
use eva_tui::{Answer, Command, History, Keys, Message, Paint, Screen};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod commands;
mod feed;

use feed::Feed;

/// How many of the person's messages are shown again when a session is opened.
const SHOW_AGAIN: usize = 3;
/// A connection that broke is made again this often, a second apart.
const TRY_AGAIN: usize = 10;
/// How long Eva waits before it asks for a step again.
const AGAIN_SOON: Duration = Duration::from_millis(200);
const EACH_SECOND: Duration = Duration::from_secs(1);

/// How the person left a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Left {
    /// The session goes on.
    Open,
    /// There is nothing more to do in it.
    Over,
}

/// Show a session and stay with it until the person leaves.
pub(crate) fn open<K: Keys, W: Write>(
    screen: &mut Screen<K, W>,
    history: &History,
    api: Arc<dyn WorkApi>,
    id: &str,
) -> io::Result<Left> {
    let mut detail = match api.get_json(&format!("{}?tail=300", session_path(id))) {
        Ok(detail) => detail,
        Err(e) => {
            screen.say(&map_work_error(e), Paint::bad)?;
            screen.close()?;
            return Ok(Left::Over);
        }
    };
    let session = extract_session_obj(&detail).clone();
    screen.say(title(&session), Paint::bold)?;
    screen.say(&format!("{}\n", about(&session).join(" · ")), Paint::dim)?;

    if bool_of(&session, &["live"]) == Some(false) || str_of(&session, &["status"]) == "ended" {
        replay_only(screen, &api, id, &detail)?;
        if bool_of(&session, &["resumable"]) != Some(true) {
            screen.say("This session is over. It takes no more messages.", Paint::dim)?;
            screen.close()?;
            return Ok(Left::Over);
        }
        let choices = [('y', "Yes"), ('n', "No")];
        if screen.choose("This session stopped. Start it again?", &choices, || None)? != Answer::Key('y') {
            screen.close()?;
            return Ok(Left::Over);
        }
        screen.set_status("Starting…")?;
        let started = api.post_json(&format!("{}/resume", session_path(id)), &json!({}));
        screen.set_status("")?;
        if let Err(e) = started {
            screen.say(&map_work_error(e), Paint::bad)?;
            screen.close()?;
            return Ok(Left::Over);
        }
        // Only what happens from now on is new.
        detail["events"] = json!([]);
        detail["session"]["status"] = json!("starting");
    }

    let (tx, events) = channel();
    let feed = Feed::new(Arc::clone(&api), id, tx);
    let numbers = Numbers::follow(Arc::clone(&api), id, Arc::clone(&feed.over));
    let cwd = PathBuf::from(str_of(&session, &["cwd"]));
    let session_title = title(&session).to_string();
    let shown_title = if session_title == "Work session" { String::new() } else { session_title.clone() };
    let mut side = WorkSide {
        facts: Facts { to: agent_name(str_of(&session, &["harness"])).replace("Eva Native", "Eva"), model: str_of(&session, &["model_override"]).to_string(), title: shown_title, place: Place::of(&cwd), gauges: before_an_answer(&session), ..Facts::default() },
        api,
        id: id.to_string(),
        title: Arc::new(Mutex::new(session_title)),
        events: Rc::new(events),
        started: Arc::clone(&feed.started),
        shown: 0,
        over: Arc::clone(&feed.over),
        stopping: None,
        asking: feed.asking.clone(),
        looked: None,
        folder: Some(cwd).filter(|folder| folder.is_dir()),
        numbers,
        history: history.clone(),
        program: str_of(&session, &["harness"]).to_string(),
        native: session["harness"] == "eva" && session["native_tools"] == true,
        attached: HashMap::new(),
        queue: Vec::new(),
    };
    // Only Eva's own steps are kept. Other programs keep theirs to themselves.
    if str_of(&session, &["harness"]) == "eva" {
        let (api, steps) = (Arc::clone(&side.api), format!("{}/steps", session_path(id)));
        let (of_change, change) = (Arc::clone(&side.api), format!("{}/change", session_path(id)));
        side.facts.look_in(id, || Details::new(move |step| match api.get_json(&format!("{steps}/{}", encode(step))) {
            Ok(found) => serde_json::from_value(found).map_err(|_| ONLY_ITS_LINE.into()),
            Err(DaemonError::NotFound { .. }) => Err(ONLY_ITS_LINE.into()),
            Err(e) => Err(map_work_error(e)),
        })
        .with_change(move || change_in(&of_change.get_json(&change).ok()?)));
    }
    thread::spawn(move || feed.run(&detail));
    converse(screen, &mut side, history, None)?;
    // Nobody reads the feed any more, so it ends too.
    let over = side.over.swap(true, Ordering::SeqCst);
    if !over {
        screen.say(&format!("The session stays open. eva work attach {id} comes back to it."), Paint::dim)?;
        screen.close()?;
    }
    Ok(if over { Left::Over } else { Left::Open })
}

fn replay_only<K: Keys, W: Write>(screen: &mut Screen<K, W>, api: &Arc<dyn WorkApi>, id: &str, detail: &Value) -> io::Result<()> {
    let (tx, events) = channel();
    let mut feed = Feed::new(Arc::clone(api), id, tx);
    feed.replay(detail);
    feed.tell(TurnEvent::Done(None));
    watch(screen, &events, false, &mut Facts::default(), &mut || {}).map(drop)
}

fn title(session: &Value) -> &str {
    Some(str_of(session, &["title"])).filter(|t| !t.is_empty()).unwrap_or("Work session")
}

/// Who works where, and how freely.
fn about(session: &Value) -> Vec<String> {
    let mut parts = vec![format!("Work in {}", str_of(session, &["project_name", "cwd"]))];
    parts.push(agent_name(str_of(session, &["harness"])).to_string());
    let model = str_of(session, &["model_override"]);
    if !model.is_empty() {
        parts.push(model.to_string());
    }
    let only_chat = str_of(session, &["harness"]) == "eva" && bool_of(session, &["native_tools"]) == Some(false);
    let access = str_of(session, &["access"]);
    parts.push(if only_chat {
        "chat only, cannot read the project".into()
    } else if !access.is_empty() {
        access.into()
    } else {
        trust_words(str_of(session, &["trust_mode"])).into()
    });
    parts
}

pub(crate) fn agent_name(harness: &str) -> &str {
    match harness {
        "eva" => "Eva Native",
        other => crate::chat::talk::engine_name(other),
    }
}

/// The same names as in the web app.
fn trust_words(mode: &str) -> &str {
    match mode {
        "read_only" => "Read only",
        "strict" => "asks before changes and commands",
        "ask" => "Ask for changes",
        "edits" => "Accept edits",
        "experienced_engineer" => "Smart",
        "turbo" => "Turbo",
        _ => "type /mode to check access",
    }
}

struct WorkSide {
    api: Arc<dyn WorkApi>,
    id: String,
    events: Rc<Receiver<TurnEvent>>,
    /// Pieces of work that began, and how many of them were shown to the end.
    started: Arc<AtomicU64>,
    shown: u64,
    over: Arc<AtomicBool>,
    /// Where the answer to a stop comes in.
    stopping: Option<Receiver<Result<Option<String>, String>>>,
    asking: Asking,
    /// When it was last looked at whether asking is off.
    looked: Option<Instant>,
    /// The name of the session, shared with `/rename`.
    title: Arc<Mutex<String>>,
    /// Where the work is done.
    folder: Option<PathBuf>,
    facts: Facts,
    numbers: Numbers,
    history: History,
    /// Who works there: `eva`, `omp`, `claude` and so on.
    program: String,
    native: bool,
    /// Only this terminal knows the original local files of messages it queued.
    attached: HashMap<String, Message>,
    queue: Queue,
}

/// The model and the level that a session is set to, for as long as no answer names them.
fn before_an_answer(session: &Value) -> Gauges {
    let set = |value: &str| Some(value.to_string()).filter(|value| !value.is_empty());
    let lane = str_of(session, &["preset"]).strip_prefix("lane:").unwrap_or_default();
    Gauges {
        model: set(str_of(session, &["current_model"])).or_else(|| set(lane.rsplit('/').next().unwrap_or_default())),
        effort: set(str_of(session, &["model_effort"]))
            .or_else(|| str_of(session, &["agent_model"]).strip_prefix("thinking:").and_then(set))
            .or_else(|| set(str_of(session, &["current_effort"]))),
        ..Gauges::default()
    }
}

/// Asks for the numbers of a session, beside the drawing: once a second while it works, and once
/// more after that.
struct Numbers {
    working: Arc<AtomicBool>,
    latest: Arc<Mutex<Option<Gauges>>>,
    queue: Arc<Mutex<Option<Queue>>>,
}

/// The messages that wait, by their ID.
type Queue = Vec<Queued>;

#[derive(Clone, PartialEq, Eq)]
struct Queued {
    id: String,
    text: String,
    files: usize,
    can_guide: bool,
}

impl Queued {
    fn shown(&self) -> String {
        match self.files {
            0 => self.text.clone(),
            1 => format!("[1 file] {}", self.text),
            n => format!("[{n} files] {}", self.text),
        }
    }
}

fn queue_of(detail: &Value) -> Queue {
    let row = |item: &Value| Queued {
        id: str_of(item, &["id"]).to_string(),
        text: str_of(item, &["message"]).to_string(),
        files: item["files"].as_array().map_or(0, Vec::len),
        can_guide: item["mode"] == "queue" && item["held"] != true && item["goes_on"] != true,
    };
    detail["queue"].as_array().into_iter().flatten().map(row).collect()
}

impl Numbers {
    fn follow(api: Arc<dyn WorkApi>, id: &str, over: Arc<AtomicBool>) -> Self {
        let (working, latest) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(None)));
        let queue = Arc::new(Mutex::new(None));
        let numbers = Self { working: Arc::clone(&working), latest: Arc::clone(&latest), queue: Arc::clone(&queue) };
        let detail = format!("{}?tail=1", session_path(id));
        let follows = Arc::clone(&over);
        let asks = Arc::clone(&api);
        thread::spawn(move || {
            let mut before = None;
            while !follows.load(Ordering::SeqCst) {
                if let Ok(found) = asks.get_json(&detail) {
                    let now = queue_of(&found);
                    if before.as_ref() != Some(&now) {
                        *queue.lock().unwrap_or_else(|e| e.into_inner()) = Some(now.clone());
                        before = Some(now);
                    }
                }
                thread::sleep(EACH_SECOND);
            }
        });
        let path = format!("{}/gauges", session_path(id));
        thread::spawn(move || {
            let mut once_more = true;
            while !over.load(Ordering::SeqCst) {
                let works = working.load(Ordering::SeqCst);
                if works || once_more {
                    match api.get_json(&path).map(serde_json::from_value) {
                        Ok(Ok(gauges)) => *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(gauges),
                        // An older Eva does not have them.
                        Err(DaemonError::NotFound { .. }) => return,
                        Ok(Err(_)) | Err(_) => {}
                    }
                }
                once_more = works;
                thread::sleep(if works { EACH_SECOND } else { AGAIN_SOON });
            }
        });
        numbers
    }

    fn take(&self) -> Option<Gauges> {
        self.latest.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    fn show_queue(&self, rows: Queue) {
        *self.queue.lock().unwrap_or_else(|e| e.into_inner()) = Some(rows);
    }

    // The idle prompt may already have read the update when the turn starts.
    // Each view gets the current queue even if the poller has seen no changes.
    fn queue_rows(&self, current: &mut Queue, empty_view: bool) -> Option<Vec<String>> {
        if let Some(update) = self.queue.lock().unwrap_or_else(|e| e.into_inner()).take() {
            *current = update;
        } else if !empty_view || current.is_empty() {
            return None;
        }
        Some(current.iter().map(Queued::shown).collect())
    }
}

impl WorkSide {
    fn guide_ready(&self) -> bool {
        self.native && self.queue.first().is_some_and(|item| item.can_guide && item.files == 0)
    }

    fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.api.post_json(&format!("{}/{path}", session_path(&self.id)), body).map_err(map_work_error)
    }

    fn input(&mut self, mode: &str, message: &Message) -> Result<Value, String> {
        let place = format!("{}/files", session_path(&self.id));
        let take_back = |id: &str| drop(self.api.send_here("DELETE", &format!("{place}/{}", encode(id)), &[], None));
        let send = |name: &str, file: &Path| match self.api.upload_here(&format!("{place}?name={}", encode(name)), file) {
            Ok((200..=299, saved)) => Ok(str_of(&saved["file"], &["id"]).to_string()),
            Ok((status, why)) => Err(Refusal::of(status, &why).message),
            Err(e) => Err(map_work_error(e)),
        };
        let files = upload(&message.files, send, take_back)?;
        let mut body = json!({ "mode": mode, "message": message.text, "submission_id": next_submission_id() });
        if !files.is_empty() {
            body["files"] = json!(files);
        }
        let res = self.post("input", &body).inspect_err(|_| files.iter().for_each(|id| take_back(id)))?;
        if let Some(rows) = res["queue"].as_array() {
            self.attached.retain(|id, _| rows.iter().any(|row| row["id"] == id.as_str()));
            if !files.is_empty() {
                if let Some(id) = rows.iter().find(|row| row["submission_id"] == body["submission_id"]).and_then(|row| row["id"].as_str()) {
                    self.attached.insert(id.to_string(), message.clone());
                }
            }
        }
        Ok(res)
    }

    fn answer(&self) -> Result<Option<String>, String> {
        const EVENTS: usize = 300;
        let detail = self.api.get_json(&format!("{}?tail={EVENTS}", session_path(&self.id))).map_err(map_work_error)?;
        let events = detail["events"].as_array().map_or(&[][..], Vec::as_slice);
        last_said(events, events.len() >= EVENTS)
    }

    /// Show the running piece of work until it is over. `Ok(false)` when the person left.
    fn stay<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        let events = Rc::clone(&self.events);
        let mut facts = std::mem::take(&mut self.facts);
        self.numbers.working.store(true, Ordering::SeqCst);
        let watched = watch(screen, &events, false, &mut facts, self);
        self.numbers.working.store(false, Ordering::SeqCst);
        self.facts = facts;
        let watched = watched?;
        self.shown += 1;
        waiting.extend(watched.waiting);
        Ok(!watched.leave)
    }

    fn place(&self) -> Spot {
        Spot {
            surface: Surface::Work,
            eva: Some(Arc::new(Through(Arc::clone(&self.api)))),
            of: Of::Work { id: self.id.clone(), native: self.program == "eva", title: Arc::clone(&self.title) },
            session: None,
            folder: self.folder.clone(),
            asks: Asks::Eva(self.asking.clone()),
            modes: Modes::Session,
            gauges: self.facts.here(),
            plan: Vec::new(),
            page: format!("app/#/work/s/{}", encode(&self.id)),
            history: self.history.clone(),
        }
    }

    fn stop_answer(&mut self) -> Option<Result<Option<String>, String>> {
        let answer = self.stopping.as_ref()?.try_recv().ok()?;
        self.stopping = None;
        Some(answer)
    }
}

impl<K: Keys, W: Write> Worker<K, W> for WorkSide {
    fn stop(&mut self) {
        let (api, id) = (Arc::clone(&self.api), self.id.clone());
        let (tx, answer) = channel();
        self.stopping = Some(answer);
        thread::spawn(move || {
            let _ = tx.send(attach_command(api.as_ref(), &id, true, AttachCommand::Stop));
        });
    }

    fn stopped(&mut self) -> Option<Result<Option<String>, String>> {
        self.stop_answer()
    }

    fn goes_on(&self) -> bool {
        true
    }

    fn gauges(&mut self) -> Option<Gauges> {
        self.numbers.take()
    }

    fn spot(&self) -> Option<Spot> {
        Some(self.place())
    }

    fn commands(&self) -> Vec<Command> {
        commands_in_work(&self.program)
    }

    fn waits(&mut self, empty_view: bool) -> Option<Vec<String>> {
        self.numbers.queue_rows(&mut self.queue, empty_view)
    }

    fn can_guide_first(&self) -> bool {
        self.guide_ready()
    }

    fn command(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Next> {
        // These need the session to be at rest. They run when the work is done.
        if matches!(name, "undo" | "redo" | "compact" | "fork" | "new" | "resume" | "review" | "init" | "export") {
            return Ok(Next::Later);
        }
        Ok(match self.act(screen, name, rest)? {
            Then::Leave => Next::Leave,
            Then::Say(message) => return self.line(screen, message),
            Then::Stay | Then::Back | Then::Run(..) | Then::Row(..) => Next::Handled,
        })
    }

    fn line(&mut self, screen: &mut Screen<K, W>, message: Message) -> io::Result<Next> {
        self.follow_up(screen, message, "queue")
    }

    fn guide(&mut self, screen: &mut Screen<K, W>, message: Message) -> io::Result<Next> {
        self.follow_up(screen, message, if self.native { "guide" } else { "steer" })
    }
}

impl WorkSide {
    /// Eva keeps the message, so it is not lost when this terminal closes.
    fn follow_up<K: Keys, W: Write>(&mut self, screen: &mut Screen<K, W>, message: Message, mode: &str) -> io::Result<Next> {
        match self.input(mode, &message) {
            Ok(res) => {
                if res.get("queue").is_some() {
                    self.numbers.show_queue(queue_of(&res));
                }
                self.facts.pasted(&message);
                show_message(screen, &message)?;
                screen.say(if mode == "guide" && !message.files.is_empty() {
                    "This message waits for the next turn with its files.\n"
                } else { "Eva reads this next.\n" }, Paint::dim)?;
            }
            Err(e) => {
                screen.editor().give_back([message]);
                screen.say(&e, Paint::bad)?;
            }
        }
        Ok(Next::Handled)
    }
}

impl<K: Keys, W: Write> Side<K, W> for WorkSide {
    fn surface(&self) -> Surface {
        Surface::Work
    }

    fn commands(&self) -> Vec<Command> {
        commands_in_work(&self.program)
    }

    fn spot(&self) -> Spot {
        self.place()
    }

    fn helper(&self) -> ChatHelper {
        ChatHelper::new(To::Work, Arc::new(Mutex::new(Here { folder: self.folder.clone(), thread: None })), None)
    }

    fn facts(&self) -> &Facts {
        &self.facts
    }

    fn record_paste(&mut self, message: &Message) {
        self.facts.pasted(message);
    }

    fn last_answer(&mut self) -> Result<Option<String>, String> {
        self.answer()
    }

    fn turn(&mut self, screen: &mut Screen<K, W>, message: &Message, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        screen.set_status("Sending…")?;
        if let Err(e) = self.input("send", message) {
            screen.set_status("")?;
            screen.editor().give_back([message.clone()]);
            screen.say(&format!("{e}\n"), Paint::bad)?;
            return Ok(true);
        }
        self.stay(screen, waiting)
    }

    fn command(&mut self, screen: &mut Screen<K, W>, name: &str, rest: &str) -> io::Result<Then> {
        self.act(screen, name, rest)
    }

    fn look_again(&mut self) {
        self.looked = None;
        let current = self.title.lock().unwrap_or_else(|e| e.into_inner()).clone();
        self.facts.title = if current == "Work session" { String::new() } else { current };
    }

    fn catch_up(&mut self, screen: &mut Screen<K, W>, waiting: &mut VecDeque<Message>) -> io::Result<bool> {
        while self.started.load(Ordering::SeqCst) > self.shown {
            if !self.stay(screen, waiting)? {
                return Ok(false);
            }
        }
        // Another window can turn asking off or on.
        if self.looked.is_none_or(|at| at.elapsed() >= LOOK_AT_ASKING) {
            self.looked = Some(Instant::now());
            self.facts.allowed = self.asking.now();
            self.facts.place.refresh();
        }
        if let Some(gauges) = self.numbers.take() {
            let before = std::mem::take(&mut self.facts.gauges);
            self.facts.gauges = Gauges { model: gauges.model.or(before.model), effort: gauges.effort.or(before.effort), ..gauges };
        }
        self.facts.show(screen, false);
        if let Some(rows) = Worker::<K, W>::waits(self, screen.zone_now().waiting.is_empty()) {
            screen.zone().waiting = rows;
        }
        // The work can be over before the stop is answered.
        if let Some(answer) = self.stop_answer() {
            say_stopped(screen, answer)?;
        }
        Ok(!self.over.load(Ordering::SeqCst))
    }
}

/// Text with its spaces. The pieces of an answer begin and end with them.
fn raw<'a>(value: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter().find_map(|k| value.get(*k).and_then(Value::as_str)).unwrap_or("")
}

/// The last thing the agent said in a session. Eva saves a message as one event when the turn ends,
/// and as many small pieces until then. `more` says that there are events before these.
fn last_said(events: &[Value], more: bool) -> Result<Option<String>, String> {
    let (mut answer, mut begins, mut over) = (String::new(), 0, true);
    for (at, event) in events.iter().enumerate() {
        let what = &event["payload"];
        let (said, whole) = match str_of(event, &["kind"]) {
            "text_delta" => (raw(what, &["delta", "text"]), false),
            "assistant_text" => (raw(what, &["text"]), true),
            "tool_start" | "user_message" => {
                over = true;
                continue;
            }
            _ => continue,
        };
        if std::mem::take(&mut over) {
            answer.clear();
            begins = at;
        } else if whole {
            answer.truncate(answer.trim_end().len());
            answer.push_str("\n\n");
        }
        answer.push_str(said);
    }
    if more && begins == 0 && events.first().is_some_and(|first| str_of(first, &["kind"]) == "text_delta") {
        return Err("This answer is still being written. Copy it when it is complete.".into());
    }
    Ok(Some(answer).filter(|answer| !answer.trim().is_empty()))
}

#[cfg(test)]
mod tests {
    use super::feed::headline;
    use super::*;
    use crate::daemon_client::DaemonError;
    use crate::work_cmd::session_detail_path;
    use crate::clipboard::{fake::{have, Fake}, System};
    use eva_tui::testing::{ctrl, key, line, press, Reader};
    use eva_tui::{Event, KeyCode};
    use std::sync::mpsc::{self, Sender};

    /// A session of one project. An answer to its approval, and a message, make it go on.
    struct Session {
        detail: Value,
        queue: Mutex<Vec<Value>>,
        posts: Mutex<Vec<(String, Value)>>,
        events: Mutex<Option<Receiver<String>>>,
        tx: Mutex<Sender<String>>,
        /// Eva takes nothing that is sent.
        refuse: bool,
        /// Eva does not say what a step is about.
        silent: bool,
        /// Paths of files that were uploaded.
        uploads: Mutex<Vec<String>>,
        off: Mutex<bool>,
    }

    impl Session {
        fn refusing(status: &str) -> Arc<Self> {
            let mut session = Arc::into_inner(Self::new(status, json!([]), json!([]))).unwrap();
            session.refuse = true;
            Arc::new(session)
        }

        fn new(status: &str, events: Value, approvals: Value) -> Arc<Self> {
            let (tx, rx) = mpsc::channel();
            let last = events.as_array().map_or(0, Vec::len);
            Arc::new(Self {
                detail: json!({
                    "session": { "id": "ws_1", "title": "Tidy the notes", "project_name": "demo-repo", "cwd": "/home/user/demo-repo",
                        "harness": "eva", "native_tools": true, "trust_mode": "ask", "status": status, "live": true },
                    "events": events, "events_last_seq": last, "pending_approvals": approvals, "pending_questions": [],
                }),
                queue: Mutex::default(),
                posts: Mutex::default(),
                events: Mutex::new(Some(rx)),
                tx: Mutex::new(tx),
                refuse: false,
                silent: false,
                uploads: Mutex::default(),
                off: Mutex::default(),
            })
        }

        fn happens(&self, events: &[Value]) {
            for event in events {
                self.tx.lock().unwrap().send(format!("data: {event}\n\n")).unwrap();
            }
        }

        fn posted(&self, path: &str) -> Vec<Value> {
            let posts = self.posts.lock().unwrap();
            posts.iter().filter(|(p, _)| p.ends_with(path)).map(|(_, body)| body.clone()).collect()
        }
    }

    struct Stream(Receiver<String>, VecDeque<u8>);

    impl io::Read for Stream {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.1.is_empty() {
                // The sender lives as long as the session, so this waits like a real connection.
                self.1.extend(self.0.recv().map(String::into_bytes).unwrap_or_default());
            }
            let n = out.len().min(self.1.len());
            for (to, byte) in out.iter_mut().zip(self.1.drain(..n)) {
                *to = byte;
            }
            Ok(n)
        }
    }

    fn event(kind: &str, payload: Value) -> Value {
        json!({ "kind": kind, "payload": payload })
    }

    fn answered(text: &str) -> [Value; 3] {
        [
            event("assistant_text", json!({ "text": text })),
            event("turn_end", json!({ "status": "completed", "model": "demo-model" })),
            event("session_status", json!({ "status": "idle" })),
        ]
    }

    impl WorkApi for Session {
        fn upload_here(&self, path: &str, _: &Path) -> Result<(u16, Value), DaemonError> {
            self.uploads.lock().unwrap().push(path.into());
            Ok((200, json!({ "file": { "id": "f_1" } })))
        }
        fn base_url(&self) -> String {
            "http://127.0.0.1:4310".into()
        }
        fn get_json(&self, path: &str) -> Result<Value, DaemonError> {
            if self.silent && path == session_detail_path("ws_1") {
                return Err(DaemonError::NotFound { message: None });
            }
            let mut detail = self.detail.clone();
            detail["queue"] = json!(*self.queue.lock().unwrap());
            Ok(detail)
        }
        fn post_json(&self, path: &str, body: &Value) -> Result<Value, DaemonError> {
            self.posts.lock().unwrap().push((path.into(), body.clone()));
            if self.refuse {
                return Err(DaemonError::Conflict("Eva is busy.".into()));
            }
            if path.ends_with("/interrupt") {
                return Ok(json!({ "ok": true, "session": { "queue_len": 1 } }));
            }
            if path.ends_with("/queue/w1/remove") {
                self.queue.lock().unwrap().clear();
                return Ok(json!({ "ok":true, "queue":[] }));
            }
            if path.ends_with("/input") && body["mode"] == "guide" {
                let mut queue = self.queue.lock().unwrap();
                queue.push(json!({ "id":"w1", "mode":"queue", "message":body["message"],
                    "files":body["files"], "submission_id":body["submission_id"] }));
                return Ok(json!({ "ok":true, "queue":*queue }));
            }
            if path.ends_with("/decide") {
                self.happens(&[event("status", json!({ "state": "approval_decided", "request_id": body["request_id"], "decision": body["decision"] }))]);
                self.happens(&answered("The file is written."));
            }
            if path.ends_with("/input") {
                self.happens(&[event("session_status", json!({ "status": "running" }))]);
                self.happens(&answered("Two files."));
            }
            Ok(json!({ "ok": true }))
        }
        fn send_here(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> Result<(u16, Value), DaemonError> {
            if !headers.contains(&("X-Eva-Agent", "active")) {
                return Ok((403, json!({ "code": "not_the_owner_here" })));
            }
            if path.ends_with("/access") {
                if method == "GET" {
                    return Ok((200, self.detail["access"].clone()));
                }
                self.posts.lock().unwrap().push((path.into(), body.cloned().unwrap_or(Value::Null)));
                return Ok((409, json!({"error":"Finish the turn first."})));
            }
            let mut off = self.off.lock().unwrap();
            if method == "POST" {
                *off = true;
                self.posts.lock().unwrap().push((path.into(), body.cloned().unwrap_or(Value::Null)));
                self.happens(&[event("status", json!({ "state": "approval_decided", "request_id": "a_2", "decision": "allow" }))]);
                self.happens(&answered("The file is written."));
            }
            *off &= method != "DELETE";
            Ok((200, json!({ "asking_off": *off, "offered": !*off, "allowed_count": u8::from(*off), "mode": "Smart",
                "boxes": [{ "ticked": true }, { "ticked": true }], "warning": "It can delete things.", "never": "Eva never wipes a disk.", "allowed": [{ "what": "cargo test", "at": "2026-12-22T12:00:00Z" }] })))
        }
        fn open_sse(&self, _: &str) -> Result<Box<dyn io::Read + Send>, DaemonError> {
            match self.events.lock().unwrap().take() {
                Some(rx) => Ok(Box::new(Stream(rx, VecDeque::new()))),
                None => Err(DaemonError::NotFound { message: None }),
            }
        }
    }

    /// Open the session at this width with someone who presses these keys.
    fn visit(session: &Arc<Session>, size: (usize, usize), steps: Vec<(&'static str, Vec<Event>)>) -> (Left, String) {
        let (left, seen, _) = visit_raw(session, size, steps);
        (left, seen)
    }

    fn visit_raw(session: &Arc<Session>, size: (usize, usize), steps: Vec<(&'static str, Vec<Event>)>) -> (Left, String, String) {
        let folder = std::env::temp_dir().join(format!("eva-attach-{}", std::process::id()));
        let history = History::for_folder(&folder, "demo-repo");
        let (mut screen, paper) = Reader::sit(size, steps);
        let left = open(&mut screen, &history, Arc::clone(session) as Arc<dyn WorkApi>, "ws_1").unwrap();
        let _ = std::fs::remove_dir_all(folder);
        let raw = paper.text();
        let seen = eva_tui::testing::show(raw.as_bytes(), size.0).join("\n");
        (left, seen, raw)
    }

    fn leave() -> Vec<(&'static str, Vec<Event>)> {
        vec![("", vec![ctrl('d')])]
    }

    fn earlier() -> Vec<Value> {
        let mut events = vec![
            event("user_message", json!({ "message": "Write notes.txt" })),
            event("approval_request", json!({ "request_id": "a_1", "summary": "Write notes.txt", "tool_name": "write" })),
            event("status", json!({ "state": "approval_decided", "request_id": "a_1", "decision": "allow" })),
        ];
        events.extend(answered("Written."));
        events
    }

    #[test]
    fn opening_a_session_shows_your_messages_its_end_and_no_answered_approval() {
        for width in [40, 100] {
            let session = Session::new("idle", json!(earlier()), json!([]));
            let steps = [vec![("Done", vec![])], leave()].concat();
            let (left, seen) = visit(&session, (width, 24), steps);
            assert_eq!(left, Left::Open);
            assert!(seen.contains("› Write notes.txt"), "{seen}");
            assert!(seen.contains("You allowed: Write notes.txt"), "{seen}");
            assert!(seen.contains("Done · demo-model"), "{seen}");
            assert!(!seen.contains("Allow once"), "{seen}");
            assert!(seen.contains("The session stays open."), "{seen}");
        }
    }

    #[test]
    fn a_waiting_approval_is_answered_and_a_message_is_sent() {
        let waiting = json!([{ "request_id": "a_2", "title": "Write notes.txt", "summary": "Write notes.txt" }]);
        let events = json!([event("user_message", json!({ "message": "Write notes.txt" }))]);
        let session = Session::new("needs_you", events, waiting);
        let steps = vec![
            ("it stays open", vec![key('y'), press(KeyCode::Enter)]),
            ("Done", line("How many files are there?")),
            ("Two files.", vec![]),
            ("Done", vec![ctrl('c')]),
            ("again", vec![ctrl('c')]),
        ];
        let (left, seen) = visit(&session, (60, 24), steps);
        assert_eq!(left, Left::Open);
        assert_eq!(session.posted("/decide"), [json!({ "request_id": "a_2", "decision": "allow" })]);
        let sent = session.posted("/input");
        assert_eq!((sent.len(), &sent[0]["message"]), (1, &json!("How many files are there?")), "{seen}");
        assert!(session.posted("/interrupt").is_empty() && session.posted("/end").is_empty());
    }

    #[test]
    fn the_answer_to_a_message_that_waited_begins_in_a_line_of_its_own() {
        let session = Session::new("running", json!([]), json!([]));
        let piece = |of: &str, text: &str| event("text_delta", json!({ "delta": text, "message_id": of }));
        let mine = event("user_message", json!({ "message": "How many?", "submission_id": format!("cli-{}-1", std::process::id()) }));
        let end = event("turn_end", json!({ "status": "completed" }));
        session.happens(&[
            piece("m1", "The notes "), mine.clone(), piece("m1", "are tidy."), piece("m2", "Two files."), end.clone(),
            mine, piece("", "None is new."), end, event("session_status", json!({ "status": "idle" })),
        ]);
        let (_, seen) = visit(&session, (60, 24), [vec![("None is new.", vec![])], leave()].concat());
        let lines: Vec<&str> = seen.lines().map(str::trim).collect();
        for line in ["The notes are tidy.", "Two files.", "None is new."] {
            assert!(lines.contains(&line), "{line} in {seen}");
        }
    }

    #[test]
    fn the_answers_of_the_rounds_of_a_goal_stand_apart() {
        let session = Session::new("running", json!([]), json!([]));
        let piece = |text: &str| event("text_delta", json!({ "delta": text }));
        session.happens(&[
            piece("Hello."), event("status", json!({ "state": "round", "round": 2 })), piece("Hello again."),
            event("turn_end", json!({ "status": "completed" })), event("session_status", json!({ "status": "idle" })),
        ]);
        let (_, seen) = visit(&session, (60, 24), [vec![("Hello again.", vec![])], leave()].concat());
        let lines: Vec<&str> = seen.lines().map(str::trim).skip_while(|line| *line != "Hello.").take(5).collect();
        assert_eq!(lines, ["Hello.", "", "Round 2", "", "Hello again."], "{seen}");
    }

    #[test]
    fn a_turn_of_eva_native_reads_as_in_a_chat() {
        let session = Session::new("running", json!([]), json!([]));
        let start = |id: &str, tool: &str, kind: &str| event("tool_start", json!({ "tool_call_id": id, "tool_name": tool, "summary": "Working", "kind": kind }));
        let over = |id: &str, tool: &str, kind: &str, state: &str, label: &str, note: &str, ms: u32| {
            event("tool_end", json!({ "tool_call_id": id, "tool_name": tool, "ok": state == "done", "summary": "An older line", "kind": kind, "state": state, "label": label, "note": note, "ms": ms }))
        };
        let piece = |of: &str, text: &str| event("text_delta", json!({ "delta": text, "message_id": of }));
        session.happens(&[
            piece("m1", "I look first.\n\n"),
            start("a", "read_file", "read"), over("a", "read_file", "read", "done", "Read src/sum.rs", "", 10),
            start("b", "read_file", "read"), over("b", "read_file", "read", "done", "Read src/cart.rs", "", 1_200),
            start("p", "update_todo", "own"), over("p", "update_todo", "own", "done", "Checklist updated", "", 1),
            start("c", "run_command", "run"), over("c", "run_command", "run", "failed", "Ran cargo test", "ended with 101", 12_000),
            over("d", "run_command", "run", "refused", "Not done: git push", "you said no", 0),
            // The answer breaks off and comes again.
            piece("m2", "The sum was wr"),
            event("status", json!({ "state": "retrying", "text": "Broke off.", "why": "The model stopped answering.", "try": 2, "of": 3, "again": true })),
            piece("m3", "The sum was wrong."),
            event("status", json!({ "state": "next_steps", "steps": ["Commit the change", "Run all tests"] })),
            event("turn_end", json!({ "status": "completed" })),
            event("session_status", json!({ "status": "idle" })),
        ]);
        let (_, seen) = visit(&session, (80, 30), vec![("Tab takes this", vec![ctrl('d')])]);
        let rows: Vec<&str> = seen.lines().map(str::trim_end).collect();
        let first = rows.iter().position(|row| *row == "I look first.").expect(&seen);
        assert_eq!(rows[first..first + 11], [
            "I look first.",
            "",
            "✓ Read src/sum.rs and src/cart.rs · 1 s",
            "× Ran cargo test · 12 s · exit 101 · Ctrl+O shows it",
            "– Not done: git push · you said no",
            "",
            "The sum was wr",
            "",
            "The model stopped answering. Eva starts this answer again, try 2 of 3.",
            "",
            "The sum was wrong.",
        ], "{seen}");
        assert!(!seen.contains("Checklist") && !seen.contains("An older line") && !seen.contains("Next:"), "{seen}");
    }

    #[test]
    fn helpers_stand_above_the_line_while_they_work() {
        let session = Session::new("running", json!([]), json!([]));
        let helper = |kind: &str, n: u8, text: &str| event(kind, json!({ "tool_call_id": format!("helper_a_{n}"), "tool_name": "task", "summary": text }));
        session.happens(&[
            event("tool_start", json!({ "tool_call_id": "t", "tool_name": "task", "summary": "Asking 2 helpers" })),
            helper("tool_start", 1, "Helper 1: Read the prices"),
            helper("tool_start", 2, "Helper 2 waits for a free place at the model server: Read the rules"),
        ]);
        let later = Arc::clone(&session);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(600));
            later.happens(&[
                helper("tool_end", 1, "Helper 1 is done: Read the prices"),
                helper("tool_end", 2, "Helper 2 is done: Read the rules"),
                event("turn_end", json!({ "status": "completed" })),
                event("session_status", json!({ "status": "idle" })),
            ]);
        });
        let steps = vec![("Helper 1 works on: Read the prices", vec![]), ("Helper 2 waits for a free place", vec![]), ("2 helpers", vec![]), ("Done", vec![ctrl('d')])];
        let (_, seen) = visit(&session, (100, 30), steps);
        assert!(seen.contains("2 helpers") && !seen.contains("Helper 1 is done: Read the prices") && !seen.contains("works on"), "{seen}");
    }

    #[test]
    fn a_file_goes_into_the_session_and_the_answer_can_be_copied() {
        let fake = Fake { takes: vec!["pbcopy"], ..Fake::default() };
        have(&fake, System::Mac);
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("table.bin");
        // Work takes files that Chat does not.
        std::fs::write(&table, b"\0\x01").unwrap();
        let session = Session::new("idle", json!([event("assistant_text", json!({ "text": "Say `ls`:\n```\nls\n```" }))]), json!([]));
        let steps = vec![
            ("Write to Eva", line("/copy code")),
            ("Copied the last code block.", line(&format!("/file {}", table.display()))),
            ("[File 1 table.bin]", line("What is it?")),
            ("Two files.", vec![]),
            ("Done", vec![ctrl('c')]),
            ("again", vec![ctrl('c')]),
        ];
        let (_, seen) = visit(&session, (60, 24), steps);
        assert_eq!(*fake.written.lock().unwrap(), [("pbcopy".to_string(), "ls".to_string())], "{seen}");
        assert_eq!(*session.uploads.lock().unwrap(), ["/api/local/work-sessions/ws_1/files?name=table.bin"]);
        let sent = session.posted("/input");
        assert_eq!((&sent[0]["message"], &sent[0]["files"]), (&json!("What is it?"), &json!(["f_1"])));
    }

    #[test]
    fn work_guidance_and_taking_it_back_keep_the_original_attachment() {
        let dir = tempfile::tempdir().unwrap();
        let table = dir.path().join("table.bin");
        std::fs::write(&table, b"\0\x01").unwrap();
        let session = Session::new("running", json!([]), json!([]));
        let steps = vec![
            ("Thinking", line(&format!("/file {}", table.display()))),
            ("[File 1 table.bin]", line("/steer Read the table")),
            ("[1 file] Read the table", vec![press(KeyCode::Up)]),
            ("[File 1 table.bin]", vec![press(KeyCode::Enter)]),
            ("Two files.", vec![]),
            ("Done", vec![ctrl('d')]),
        ];
        let (_, seen) = visit(&session, (100, 25), steps);
        assert_eq!(session.posted("/queue/w1/remove").len(), 1, "{seen}");
        let sent = session.posted("/input");
        assert_eq!(sent.len(), 2, "{seen}");
        assert_eq!((&sent[0]["mode"], &sent[1]["mode"]), (&json!("guide"), &json!("queue")));
        assert!(sent.iter().all(|body| body["message"] == "Read the table" && body["files"] == json!(["f_1"])), "{sent:?}");
        assert_eq!(session.uploads.lock().unwrap().len(), 2);
    }

    #[test]
    fn the_active_work_view_keeps_the_queue_already_read_by_the_idle_prompt() {
        let numbers = Numbers { working: Arc::default(), latest: Arc::default(), queue: Arc::default() };
        let mut current = Queue::new();
        numbers.show_queue(queue_of(&json!({"queue":[{"id":"w1", "mode":"queue", "message":"Read it"}]})));
        let idle = numbers.queue_rows(&mut current, true).unwrap();
        assert_eq!(idle, ["Read it"]);
        assert!(numbers.queue_rows(&mut current, false).is_none());
        assert_eq!(numbers.queue_rows(&mut current, true), Some(idle));
        assert!(current[0].can_guide && current[0].id == "w1");
        numbers.show_queue(Queue::new());
        assert_eq!(numbers.queue_rows(&mut current, true), Some(Vec::new()));
        assert!(current.is_empty());
    }

    #[test]
    fn enter_guides_the_displayed_work_message_without_stopping_or_resuming() {
        for keys in [vec![press(KeyCode::Enter)], line("/steer")] {
            let session = Session::new("running", json!([]), json!([]));
            session.queue.lock().unwrap().push(json!({"id":"w1", "mode":"queue", "message":"Read it"}));
            let steps = vec![("Enter send after step", keys), ("Eva reads this next.", vec![ctrl('c')])];
            let (_, seen) = visit(&session, (100, 25), steps);
            assert_eq!(session.posted("/queue/w1/guide").len(), 1, "{seen}");
            assert!(session.posted("/queue/w1/send").is_empty());
            assert!(session.posted("/interrupt").is_empty());
        }
    }

    #[test]
    fn empty_enter_never_releases_held_work_or_interrupts_for_an_unsupported_row() {
        for (program, row) in [
            ("eva", json!({"held":true})),
            ("eva", json!({"files":[{"id":"f_1"}]})),
            ("omp", json!({})),
        ] {
            let mut session = Session::new("running", json!([]), json!([]));
            let detail = &mut Arc::get_mut(&mut session).unwrap().detail["session"];
            detail["harness"] = json!(program);
            detail["native_tools"] = json!(program == "eva");
            let mut item = json!({"id":"w1", "mode":"queue", "message":"Leave this waiting"});
            item.as_object_mut().unwrap().extend(row.as_object().unwrap().clone());
            session.queue.lock().unwrap().push(item);
            let steps = vec![
                ("Thinking", vec![]), ("Leave this waiting", vec![press(KeyCode::Enter)]),
                ("", line("/steer")), ("Write your message behind /steer.", vec![ctrl('c')]),
            ];
            let (_, _, raw) = visit_raw(&session, (100, 25), steps);
            assert!(!raw.contains("Enter send after step") && !raw.contains("Enter sends next"), "{raw}");
            for path in ["/queue/w1/send", "/queue/w1/guide", "/queue/w1/remove", "/interrupt"] {
                assert!(session.posted(path).is_empty(), "{program} {path}: {raw}");
            }
        }
    }

    #[test]
    fn a_held_work_message_can_still_be_sent_explicitly_when_idle() {
        let session = Session::new("idle", json!(earlier()), json!([]));
        session.queue.lock().unwrap().push(json!({"id":"w1", "mode":"queue", "message":"Read it", "held":true}));
        let steps = vec![("Done", line("/queue now")), ("Eva reads this next.", vec![ctrl('d')])];
        let (_, seen) = visit(&session, (100, 25), steps);
        assert_eq!(session.posted("/queue/w1/send").len(), 1, "{seen}");
        assert!(session.posted("/interrupt").is_empty());
    }

    #[test]
    fn taking_back_a_work_message_from_another_terminal_preserves_its_files() {
        let session = Session::new("running", json!([]), json!([]));
        session.queue.lock().unwrap().push(json!({"id":"w1", "mode":"queue", "message":"Read it", "files":[{"id":"f_1"}]}));
        let steps = vec![("[1 file] Read it", vec![press(KeyCode::Up)]), ("stays in the queue", vec![ctrl('c')])];
        visit(&session, (100, 25), steps);
        assert!(session.posted("/queue/w1/remove").is_empty());
    }

    #[test]
    fn the_last_answer_of_a_session_is_taken_whole_or_not_at_all() {
        let text = |text: &str| event("assistant_text", json!({ "text": text }));
        let piece = |text: &str| event("text_delta", json!({ "delta": text }));
        let step = event("tool_start", json!({ "title": "Look" }));
        let said = |events: &[Value], more| last_said(events, more).unwrap();
        assert_eq!(said(&[text("Before."), step.clone(), text("First.\n"), text("Second.")], true).unwrap(), "First.\n\nSecond.");
        // While it is written it comes in pieces, and the first ones may be too far back.
        let pieces = [piece("Hel"), piece("lo.")];
        assert_eq!(said(&pieces, false).unwrap(), "Hello.");
        assert_eq!(said(&[&[step.clone()], &pieces[..]].concat(), true).unwrap(), "Hello.");
        assert!(last_said(&pieces, true).unwrap_err().contains("still being written"));
        assert_eq!(said(&[step], true), None);
    }

    #[test]
    fn leaving_at_an_approval_leaves_it_undecided_and_only_escape_stops_the_work() {
        let waiting = json!([{ "request_id": "a_2", "title": "Write notes.txt" }]);
        let session = Session::new("needs_you", json!([]), waiting);
        let (left, seen) = visit(&session, (60, 24), vec![("it stays open", vec![ctrl('c')])]);
        assert_eq!(left, Left::Open);
        assert!(session.posts.lock().unwrap().is_empty(), "{seen}");
        assert!(seen.contains("Not decided. It waits for your answer."), "{seen}");

        let session = Session::new("running", json!([]), json!([]));
        let steps = vec![("Thinking", vec![press(KeyCode::Esc)]), ("", vec![ctrl('c')])];
        visit(&session, (60, 24), steps);
        // The request to stop is sent from another thread.
        for _ in 0..200 {
            if !session.posted("/interrupt").is_empty() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("Escape did not stop the work");
    }

    #[test]
    fn the_question_about_a_folder_has_its_own_answers_in_an_open_session() {
        let trust = json!({ "yes": eva_trust::YES, "no": eva_trust::NO });
        for (typed, sent) in [(vec![key('1')], Some("allow")), (vec![key('3')], Some("deny")), (vec![key('4')], Some("later")), (vec![ctrl('c')], None)] {
            let waiting = json!([{ "request_id": "folder_1", "tool_name": "trust_folder", "title": eva_trust::QUESTION, "summary": eva_trust::QUESTION,
                "detail": "This folder brings 1 hook.", "trust": trust }]);
            let session = Session::new("needs_you", json!([]), waiting);
            // The answers leave the screen with the question, so they are looked for while it stands.
            let mut steps = vec![(eva_trust::NO, vec![]), ("it stays open", typed)];
            if sent.is_some() {
                steps.push(("Done", vec![ctrl('d')]));
            }
            let (left, seen, raw) = visit_raw(&session, (90, 30), steps);
            assert_eq!(left, Left::Open);
            assert!(raw.contains(eva_trust::QUESTION) && raw.contains("This folder brings 1 hook."), "{raw}");
            assert!(!raw.contains("Tell Eva") && !seen.contains("Tell Eva"), "{seen}");
            let wanted: Vec<_> = sent.iter().map(|decision| json!({ "request_id": "folder_1", "decision": decision })).collect();
            assert_eq!(session.posted("/decide"), wanted, "{seen}");
        }
    }

    #[test]
    fn leaving_a_session_ends_its_connection() {
        let session = Session::new("idle", json!(earlier()), json!([]));
        visit(&session, (60, 24), [vec![("Done", vec![])], leave()].concat());
        // Eva sends a sign of life every few seconds, also when nothing happens.
        let ping = || session.tx.lock().unwrap().send(": ping\n\n".into());
        for _ in 0..200 {
            if ping().is_err() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("the connection is still read");
    }

    #[test]
    fn a_stop_says_what_it_holds_back_or_why_it_did_not_work() {
        let session = Session::new("running", json!([]), json!([]));
        let steps = vec![("Thinking", vec![press(KeyCode::Esc)]), ("1 message is waiting", vec![ctrl('c')])];
        visit(&session, (100, 24), steps);

        let session = Session::refusing("running");
        let steps = vec![("Thinking", vec![press(KeyCode::Esc)]), ("Eva is busy.", vec![]), ("Thinking", vec![ctrl('c')])];
        let (_, seen) = visit(&session, (100, 24), steps);
        assert!(seen.contains("Eva is busy."), "{seen}");
    }

    #[test]
    fn a_question_left_open_is_not_called_skipped() {
        let mut session = Arc::into_inner(Session::new("needs_you", json!([]), json!([]))).unwrap();
        session.detail["pending_questions"] = json!([{ "request_id": "q_1", "method": "ask", "title": "Which branch?", "options": ["main", "next"] }]);
        let session = Arc::new(session);
        let (left, seen) = visit(&session, (60, 24), vec![("Esc: no answer", vec![ctrl('c')])]);
        assert_eq!(left, Left::Open);
        assert!(session.posts.lock().unwrap().is_empty(), "{seen}");
        assert!(seen.contains("Not answered. It waits for your answer.") && !seen.contains("skipped"), "{seen}");
    }

    #[test]
    fn an_approval_says_why_it_is_asked_and_shows_the_exact_command() {
        let waiting = json!([{ "request_id": "a_2", "summary": "Run a command", "command": "grep 'a   b' notes.txt",
            "reason": "This request may use a secret." }]);
        let session = Session::new("needs_you", json!([]), waiting);
        let (_, _, raw) = visit_raw(&session, (60, 24), vec![("it stays open", vec![ctrl('c')])]);
        assert!(raw.contains("│ grep 'a   b' notes.txt"), "{raw}");
        assert!(raw.contains("This request may use a secret."), "{raw}");
    }

    #[test]
    fn an_approval_shows_what_a_terminal_would_hide() {
        for (command, parts) in [
            ("echo safe #\x1b]\ntouch HIDDEN", vec!["echo safe #\\x1b]", "touch HIDDEN"]),
            ("echo safe #\x1b[99999 && touch HIDDEN", vec!["echo safe #\\x1b[99999 && touch HIDDEN"]),
            ("rm a\u{202e}txt\rls", vec!["rm a<U+202E>txt\\x0dls"]),
        ] {
            let waiting = json!([{ "request_id": "a_2", "summary": "Run the \u{200b}script", "command": command, "reason": "This\x1b[8m deletes." }]);
            let session = Session::new("needs_you", json!([]), waiting);
            let (_, _, raw) = visit_raw(&session, (100, 24), vec![("it stays open", vec![ctrl('c')])]);
            assert!(parts.iter().all(|p| raw.contains(p)) && raw.contains("run the <U+200B>script") && raw.contains("This\\x1b[8m deletes."), "{raw}");
        }
    }

    #[test]
    fn a_step_is_shown_to_its_last_line_or_has_no_yes() {
        let long = (1..=300).map(|n| format!("KEY_{n}=value\n")).collect::<String>() + "LAST_KEY=value";
        let step = |detail: &str| json!({ "request_id": "a_2", "summary": "Write config/.env", "path": "config/.env", "detail": detail, "session_allow_key": "file", "covered": true });
        let session = Session::new("needs_you", json!([]), json!([step(&long)]));
        let (_, _, raw) = visit_raw(&session, (100, 24), vec![("it stays open", vec![key('y'), press(KeyCode::Enter)]), ("Done", vec![ctrl('d')])]);
        assert!(raw.contains("KEY_1=value") && raw.contains("LAST_KEY=value"), "{raw}");
        assert_eq!(session.posted("/decide"), [json!({ "request_id": "a_2", "decision": "allow" })]);

        // Its program left something out, or Eva could not read more than the event has.
        let mut part = step("KEY_1=value");
        part["cut"] = json!(true);
        let cut = || Session::new("needs_you", json!([]), json!([part]));
        let lost = || {
            let mut session = Arc::into_inner(Session::new("running", json!([]), json!([]))).unwrap();
            session.silent = true;
            session.happens(&[event("approval_request", step("Write config/.env"))]);
            Arc::new(session)
        };
        for session in [cut(), lost()] {
            let yes = vec![key('y'), key('a'), key('e'), ctrl('c')];
            let (_, _, raw) = visit_raw(&session, (100, 24), vec![("it stays open", yes)]);
            assert!(raw.contains("it can only be denied here") && !raw.contains("Allow once"), "{raw}");
            assert!(session.posted("/decide").is_empty() && session.posted("/api/asking-off").is_empty(), "{raw}");
        }
        let mut hidden = Arc::into_inner(cut()).unwrap();
        hidden.detail["access"] = json!({
            "effective_trust_mode":"ask", "level":"balanced",
            "options":[{"id":"experienced_engineer", "allowed":true}]
        });
        let hidden = Arc::new(hidden);
        let (_, _, raw) = visit_raw(&hidden, (100, 24), vec![
            ("it stays open", line("/mode smart")),
            ("it stays open", vec![ctrl('c')]),
        ]);
        assert!(hidden.posted("/access").is_empty() && hidden.posted("/decide").is_empty(), "{raw}");

        for session in [cut(), lost()] {
            let (_, seen) = visit(&session, (100, 24), vec![("it stays open", vec![key('n'), press(KeyCode::Enter)]), ("Done", vec![ctrl('d')])]);
            assert_eq!(session.posted("/decide"), [json!({ "request_id": "a_2", "decision": "deny" })], "{seen}");
        }
    }

    #[test]
    fn a_headline_leaves_the_command_to_the_line_below() {
        let said = |summary: &str, command: &str| headline(&json!({ "summary": summary, "command": command }));
        assert_eq!(said("Running sh -c make demo", "make demo"), "Run a command");
        assert_eq!(said("run: make demo, for up to 5 minutes", "make demo"), "Run a command for up to 5 minutes");
        assert_eq!(said("Run the release script", "make demo"), "Run the release script");
        assert_eq!(said("Running a check", ""), "Running a check");
    }

    #[test]
    fn changing_work_access_offers_only_the_agents_choices_and_keeps_grants_on_refusal() {
        let mut session = Arc::into_inner(Session::new("idle", json!([]), json!([]))).unwrap();
        session.detail["access"] = json!({
            "trust_mode":"ask", "effective_trust_mode":"ask", "access":"Ask for changes",
            "level":"balanced", "everything":true, "counts":"Switch Read only between turns.",
            "options":[
                {"id":"read_only", "label":"Read only", "allowed":true},
                {"id":"ask", "label":"Ask for changes", "allowed":true}
            ]
        });
        *session.off.lock().unwrap() = true;
        let session = Arc::new(session);
        let steps = vec![
            ("Write to Eva", line("/permissions status")),
            ("Protected actions can still ask", line("/mode edits")),
            ("That mode is not available here", line("/mode read-only")),
            ("Finish the turn first.", vec![ctrl('d')]),
        ];
        let (_, seen) = visit(&session, (100, 24), steps);
        assert_eq!(session.posted("/access"), [json!({"trust_mode":"read_only"})], "{seen}");
        assert!(*session.off.lock().unwrap(), "the refused change did not revoke the existing grant");
        assert!(session.posted("/decide").is_empty() && session.posted("/input").is_empty());
    }

    #[test]
    fn shift_tab_cannot_quietly_give_a_read_only_session_more_access() {
        let mut session = Arc::into_inner(Session::new("idle", json!([]), json!([]))).unwrap();
        session.detail["access"] = json!({
            "trust_mode":"read_only", "effective_trust_mode":"read_only", "access":"Read only",
            "level":"balanced", "everything":false,
            "options":[{"id":"read_only", "allowed":true}, {"id":"strict", "allowed":true}]
        });
        let session = Arc::new(session);
        let (_, seen) = visit(&session, (100, 24), vec![
            ("Write to Eva", line("/mode next")),
            ("Read only. Type /mode to change access", vec![ctrl('d')]),
        ]);
        assert!(session.posted("/access").is_empty() && session.posted("/input").is_empty(), "{seen}");
    }

    #[test]
    fn ask_during_a_native_work_question_revokes_grants_and_leaves_the_choice_open() {
        let waiting = json!([{ "request_id": "a_2", "summary": "Change a file", "reason": "This changes a file." }]);
        let session = Session::new("needs_you", json!([]), waiting);
        *session.off.lock().unwrap() = true;
        let steps = vec![
            ("it stays open", line("/ask")),
            ("asks again", vec![]),
            ("it stays open", vec![key('n'), press(KeyCode::Enter)]),
            ("Done", vec![ctrl('d')]),
        ];
        let (_, seen) = visit(&session, (100, 24), steps);
        assert!(!*session.off.lock().unwrap(), "{seen}");
        assert_eq!(session.posted("/decide"), [json!({ "request_id":"a_2", "decision":"deny" })]);
    }

    #[test]
    fn everything_needs_a_second_yes_and_the_screen_says_that_asking_is_off() {
        let waiting = |covered: bool| json!([{ "request_id": "a_2", "summary": "Run a command", "command": "cargo test", "folder": "/home/user/demo-repo",
            "covered": covered, "session_allow_key": "bash", "reason": "This is not a known check." }]);
        let session = Session::new("needs_you", json!([]), waiting(true));
        let steps = vec![
            ("it stays open", vec![key('e'), press(KeyCode::Enter)]),
            ("It can delete things.", vec![]),
            ("Eva never wipes a disk.", vec![]),
            ("Keep asking", vec![key('n')]),
            ("it stays open", vec![key('e'), press(KeyCode::Enter)]),
            ("It can delete things.", vec![]),
            ("Keep asking", vec![key('y')]),
            ("Done", vec![]),
            ("Allow everything · demo-repo", line("/allowed")),
            ("Ran without a question: 1", line("/ask")),
            ("asks again", vec![]),
            ("Smart · demo-repo", vec![ctrl('d')]),
        ];
        let (_, seen, raw) = visit_raw(&session, (100, 24), steps);
        assert!(!seen.contains("It can delete things."), "card clears after choice: {seen}");
        assert!(raw.contains("? Eva wants to run a command") && seen.contains("Allowed this session · /ask restores questions"), "{seen}");
        assert!(!raw.contains("in the folder"), "it is the folder of the session: {raw}");
        assert_eq!(session.posted("/api/asking-off"), [json!({ "session_id": "ws_1", "understood": true, "in_my_name": true, "deletes": true })]);
        assert!(session.posted("/decide").is_empty(), "Eva answers the question that waited: {seen}");
        assert!(seen.contains("Ran without a question: 1") && !*session.off.lock().unwrap(), "{seen}");

        let session = Session::new("needs_you", json!([]), waiting(false));
        let (_, seen) = visit(&session, (100, 24), vec![("it stays open", vec![ctrl('c')])]);
        assert!(!seen.contains("Allow everything"), "{seen}");
    }

    #[test]
    fn a_deleted_session_is_not_called_kept() {
        let session = Session::new("idle", json!(earlier()), json!([]));
        // The connection ends, and Eva does not know the session any more.
        drop(std::mem::replace(&mut *session.tx.lock().unwrap(), mpsc::channel().0));
        let (left, seen) = visit(&session, (60, 24), vec![("Did not work", vec![])]);
        assert_eq!(left, Left::Over);
        assert!(!seen.contains("kept"), "{seen}");
    }

    #[test]
    fn what_the_mode_let_run_is_counted_under_allowed() {
        let ran = |state: &str, text: &str| event("status", json!({ "state": state, "tool_name": "run_command", "command": "cargo test", "text": text }));
        let events = json!([ran("auto_allowed", "The mode of this session allows it."), ran("policy_auto_approved", "Smart allows familiar checks."), ran("auto_allowed", "Asking is off.")]);
        let session = Session::new("idle", events, json!([]));
        let (_, seen) = visit(&session, (100, 24), vec![("Write to Eva", line("/allowed")), ("2 steps ran", vec![ctrl('d')])]);
        assert!(seen.contains("2 steps ran without a question, because the mode allows them."), "{seen}");
    }

    #[test]
    fn effort_and_model_recognize_a_work_session_lane() {
        struct NeonSession {
            effort: Mutex<String>,
            posts: Mutex<Vec<(String, Value)>>,
            events: Mutex<Option<Receiver<String>>>,
            _tx: Mutex<Sender<String>>,
        }
        impl WorkApi for NeonSession {
            fn base_url(&self) -> String { "http://127.0.0.1:4310".into() }
            fn get_json(&self, path: &str) -> Result<Value, DaemonError> {
                if path.ends_with("/gauges") {
                    return Err(DaemonError::NotFound { message: None });
                }
                let effort = self.effort.lock().unwrap().clone();
                Ok(json!({
                    "session": {
                        "id": "ws_1", "title": "Neon work", "project_name": "demo-repo", "cwd": "/home/user/demo-repo",
                        "harness": "eva", "preset": "lane:neon", "model_effort": effort, "current_effort": if effort.is_empty() { "high" } else { &effort },
                        "native_tools": true, "trust_mode": "experienced_engineer", "status": "idle", "live": true,
                    },
                    "events": [], "events_last_seq": 0, "pending_approvals": [], "pending_questions": [],
                }))
            }
            fn post_json(&self, path: &str, body: &Value) -> Result<Value, DaemonError> {
                self.posts.lock().unwrap().push((path.into(), body.clone()));
                if path.ends_with("/choice") {
                    let level = body["agent_model"].as_str().and_then(|s| s.strip_prefix("thinking:")).unwrap_or("");
                    *self.effort.lock().unwrap() = level.into();
                }
                Ok(json!({ "ok": true }))
            }
            fn send_here(&self, _: &str, path: &str, _: &[(&str, &str)], _: Option<&Value>) -> Result<(u16, Value), DaemonError> {
                let body = match path {
                    "/api/local/model-connections" => json!({
                        "catalog": [{
                            "kind": "lane", "engine": "harness", "selector": "lane:neon",
                            "model": "gemini-4-neon", "model_label": "Gemini 4 Neon",
                            "category": "cloud", "provider": "google-vertex", "provider_label": "Vertex AI",
                            "ready": true, "can_use_in_chat": true,
                            "thinking_levels": ["low", "medium", "high", "xhigh"], "default_thinking": "high",
                        }],
                        "active_summary": { "chat": { "engine": "harness", "preset": "lane:neon" } },
                    }),
                    "/api/local/harness-defaults" => json!({ "chat_engine": "harness" }),
                    _ => json!({ "asking_off": false, "offered": false, "allowed_count": 0, "mode": "Smart" }),
                };
                Ok((200, body))
            }
            fn open_sse(&self, _: &str) -> Result<Box<dyn io::Read + Send>, DaemonError> {
                match self.events.lock().unwrap().take() {
                    Some(rx) => Ok(Box::new(Stream(rx, VecDeque::new()))),
                    None => Err(DaemonError::NotFound { message: None }),
                }
            }
        }
        let (tx, rx) = mpsc::channel();
        let api = Arc::new(NeonSession { effort: Mutex::default(), posts: Mutex::default(), events: Mutex::new(Some(rx)), _tx: Mutex::new(tx) });
        let folder = tempfile::tempdir().unwrap();
        let history = History::for_folder(folder.path(), "demo-repo");
        let steps = vec![
            ("Write to Eva", line("/settings")),
            ("What should be different?", vec![press(KeyCode::Esc)]),
            ("Write to Eva", line("/model")),
            ("Choose a model", vec![press(KeyCode::Esc)]),
            ("Write to Eva", line("/effort low")),
            ("thinks with low effort", line("/effort")),
            ("How long should the model think?", vec![press(KeyCode::Down), press(KeyCode::Down), press(KeyCode::Enter)]),
            ("thinks with high effort", line("/effort high")),
            ("thinks with high effort", vec![ctrl('d')]),
        ];
        let (mut screen, paper) = Reader::sit((100, 24), steps);
        open(&mut screen, &history, Arc::clone(&api) as Arc<dyn WorkApi>, "ws_1").unwrap();
        let raw = eva_tui::visible(&paper.text());
        let seen = eva_tui::testing::show(paper.text().as_bytes(), 100).join("\n");
        assert!(!seen.contains("has no effort setting here"), "{seen}");
        let raw_rows: Vec<&str> = raw.lines().flat_map(|row| row.split("\\x0d")).collect();
        assert!(raw_rows.iter().any(|row| row.contains("1 Model") && row.contains("neon · this session")), "{raw}");
        assert!(raw_rows.iter().any(|row| row.contains("2 Thinking") && row.contains("high · this session")), "{raw}");
        assert!(raw_rows.iter().any(|row| row.contains("Gemini 4 Neon") && row.contains("in use")), "{raw}");
        assert!(!raw_rows.iter().any(|row| row.contains("Eva's order") && row.contains("in use")), "{raw}");
        let choices: Vec<Value> = api.posts.lock().unwrap().iter().filter(|(p, _)| p.ends_with("/choice")).map(|(_, b)| b.clone()).collect();
        assert_eq!(choices, [
            json!({"harness": "eva", "preset": "lane:neon", "model_connection": "", "agent_model": "thinking:low"}),
            json!({"harness": "eva", "preset": "lane:neon", "model_connection": "", "agent_model": "thinking:high"}),
            json!({"harness": "eva", "preset": "lane:neon", "model_connection": "", "agent_model": "thinking:high"}),
        ]);
    }
}
