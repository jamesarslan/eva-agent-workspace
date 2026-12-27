//! Only direct owner requests can start a screen or give a thread control.
//! Both human and agent input carry a generation, checked again at the head
//! of the queue. Taking over invalidates pending clicks and pending approvals.
//! A window that is closed or loaded again takes nothing over: nothing happens on
//! the screen until somebody sees it again, and after a while its control ends.
use super::{ended, live::Live, signin::SignIns, sites, Action, ChildGuard, Result, Start};
use crate::{
    agent_spaces::{self, Preferences, Screen},
    db::EvaDb,
    AppState,
};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{
    extract::{rejection::JsonRejection, ConnectInfo, Path, State},
    Extension, Json,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    mpsc::{self, Receiver, SyncSender},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

mod open;

/// A browser that nobody uses ends after this time. The next start brings its pages back.
const IDLE: Duration = Duration::from_secs(15 * 60);
const WATCH: Duration = Duration::from_secs(35);
/// How long a chat keeps the control of a screen that nobody sees. No step happens in this time.
const KEPT: Duration = Duration::from_secs(180);
/// How long one step waits for the window to come back. Longer than the check-in of a second one.
const COMES_BACK: Duration = Duration::from_secs(15);
/// A browser that stopped is started again, but not one that stops over and over.
const STEADY: Duration = Duration::from_secs(600);
/// A routine leaves a screen alone while its owner is using it.
const HANDS_ON: Duration = Duration::from_secs(120);
/// The steps a person can take on the screen.
const BY_HAND: [&str; 18] = [
    "open", "new", "tab", "close", "reload", "back", "forward", "click", "move", "down", "up",
    "scroll", "type", "key", "terminal", "files", "accept", "dismiss",
];

/// The launcher takes a target selected from Eva's saved machines. Neither
/// browser input nor tool arguments are ever passed to the remote shell.
pub(crate) fn remote_command(db: &EvaDb, target: &str) -> Result<Command> {
    let store = agent_spaces::machines(db);
    let machine = store
        .list()
        .into_iter()
        .find(|m| m.target == target)
        .ok_or("computer")?;
    if machine.os == Some(eva_machines::RemoteOs::Windows) {
        return Err("computer");
    }
    let args = store.batch_ssh_argv(target).map_err(|_| "computer")?;
    #[cfg(windows)]
    let ssh = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("computer")?)
        .join("System32/OpenSSH/ssh.exe");
    #[cfg(unix)]
    let ssh = "/usr/bin/ssh";
    let mut remote = Command::new(ssh);
    remote.args(&args[1..]).args([
        "-T",
        "-o",
        "ClearAllForwardings=yes",
        "-o",
        "ForwardAgent=no",
        "-o",
        "ForwardX11=no",
        "-o",
        "PermitLocalCommand=no",
        "--",
        target,
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        remote.creation_flags(0x08000000);
    }
    remote
        .current_dir(db.data_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(remote)
}

fn command(db: &EvaDb, p: &Preferences) -> Result<Command> {
    let target = &p.options.machine;
    if !target.is_empty() {
        let mut remote = remote_command(db, target)?;
        // An Eva on that computer usually answers on the same port.
        let port = super::OWN_PORT.get().map_or(String::new(), |port| format!(" {}={port}", super::OWN_PORT_KEY));
        remote.arg(format!(r#"exec env EVA_HOME="$HOME/.local/share/eva-screens"{port} "$HOME/.local/lib/eva/screen/eva-d" screen-host"#));
        return Ok(remote);
    }
    super::signin::clear(&db.data_dir(), &p.profile_id);
    let mut cmd = Command::new(std::env::current_exe().map_err(|_| "unavailable")?);
    cmd.arg("screen-host").env("EVA_HOME", db.data_dir());
    eva_router::without_own_keys(&mut cmd);
    if let Some(port) = super::OWN_PORT.get() {
        cmd.env(super::OWN_PORT_KEY, port.to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.current_dir(db.data_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    Ok(cmd)
}

/// The same command each time, for a browser that has to be started again.
fn opener(db: &EvaDb, p: &Preferences) -> impl Fn() -> Result<Command> + Send + 'static {
    let (db, p) = (db.clone(), p.clone());
    move || command(&db, &p)
}

trait Transport: Send {
    fn exchange(&mut self, data: &Value) -> Result<Value>;
}
struct Worker {
    child: ChildGuard,
    input: Option<ChildStdin>,
    replies: Receiver<Value>,
}
impl Worker {
    /// Lines the helper sends on its own go to `live`, never to a request.
    fn connect(mut cmd: Command, live: Live) -> Result<Self> {
        let mut child = ChildGuard(cmd.spawn().map_err(|_| "unavailable")?);
        let out = child.0.stdout.take().ok_or("unavailable")?;
        let (send, replies) = mpsc::sync_channel(1);
        std::thread::Builder::new()
            .name("screen-reader".into())
            .spawn(move || {
                let mut reader = BufReader::new(out);
                loop {
                    let mut line = Vec::new();
                    if (&mut reader)
                        .take(super::MAX_REPLY)
                        .read_until(b'\n', &mut line)
                        .is_err()
                        || line.last() != Some(&b'\n')
                    {
                        break;
                    }
                    let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
                        break;
                    };
                    if msg["push"].is_string() {
                        live.take(msg);
                    } else if !msg["ok"].is_boolean() || send.send(msg).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| "unavailable")?;
        let input = child.0.stdin.take();
        Ok(Self {
            child,
            input,
            replies,
        })
    }
}
/// Everything else a helper may answer.
#[rustfmt::skip]
const FIELDS: [&str; 49] = [
    "ok", "desktop", "temporary", "width", "height", "live", "language", "tabs", "page", "windows",
    "text", "links", "above", "below", "items_below", "front", "gone", "path", "asks", "whole",
    "loading", "opening", "problem", "dialog", "said", "document", "changes", "busy", "waiting", "found",
    "by", "done", "element", "role", "name", "near", "href", "download", "submits", "secret",
    "unseen", "framed", "box", "x", "y", "robot", "check", "login", "words",
];
fn valid_frame_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

// Only the viewer gets picture data and the full address of a page. The helper can omit the picture
// when it echoes the ID of the frame this particular viewer already has.
// Control metadata is always set locally, never by an SSH peer.
fn screen_fields(request: &Value, mut answer: Value) -> Result<Value> {
    let frame = request["op"] == "frame";
    let id = answer["frame_id"].as_str().filter(|s| valid_frame_id(s));
    let identified = frame && id.is_some();
    let reuse = identified
        && answer["unchanged"] == true
        && id == request["frame_id"].as_str()
        && answer.get("image").is_none();
    if frame && !reuse && answer["image"].as_str().is_none_or(str::is_empty) {
        return Err("page");
    }
    answer
        .as_object_mut()
        .ok_or("closed")?
        .retain(|key, value| match key.as_str() {
            "image" => frame,
            "format" => frame && matches!(value.as_str(), Some("jpeg" | "png")),
            "frame_id" => identified,
            "unchanged" => reuse,
            "addresses" => request["op"] == "addresses",
            "url" => !request["surface"].is_string() || request["surface"] == "",
            _ => FIELDS.contains(&key.as_str()),
        });
    Ok(answer)
}

impl Transport for Worker {
    fn exchange(&mut self, data: &Value) -> Result<Value> {
        let input = self.input.as_mut().ok_or("closed")?;
        writeln!(input, "{data}")
            .and_then(|_| input.flush())
            .map_err(|_| "closed")?;
        let answer = self
            .replies
            .recv_timeout(Duration::from_secs(18))
            .map_err(|_| "closed")?;
        if answer["ok"] == true {
            screen_fields(data, answer)
        } else {
            Err(match answer["error"].as_str() {
                Some("folder") => "folder",
                Some("chrome") => "chrome",
                Some("display") => "display",
                Some("app") => "app",
                Some("tab") => "tab",
                Some("closed") => "closed",
                Some("url") => "url",
                Some("key") => "key",
                Some("busy") => "busy",
                Some("slow") => "slow",
                Some("dialog") => "dialog",
                Some("no question") => "no question",
                _ => "page",
            })
        }
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        drop(self.input.take());
        for _ in 0..50 {
            if !matches!(self.child.0.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

struct Ticket {
    serial: u64,
    request: Value,
    reply: SyncSender<Result<Value>>,
}
struct Guard {
    serial: AtomicU64,
    closed: AtomicBool,
    last_view: Mutex<Instant>,
    /// The window said that it goes away, so nobody sees the screen until one looks again.
    left: AtomicBool,
    /// A step waited for the window in vain. The next one does not wait again.
    gave_up: AtomicBool,
    /// A routine is reading saved sites. Nobody has to watch it.
    routine: AtomicBool,
    /// Why each holder lost control, by its number.
    ended: Mutex<HashMap<u64, &'static str>>,
    /// The browser was started again and the agent has not heard of it.
    restarted: AtomicBool,
    /// The agent waits for a person to answer a check on the page, and
    /// whether that person has the screen for it now.
    needs_person: AtomicBool,
    helping: AtomicBool,
    /// What viewers see right now.
    live: Live,
    idle: Duration,
    /// The pages of a browser that ended because nobody used it. They stay in memory, and no
    /// agent reads their full addresses.
    pages: Mutex<Vec<String>>,
}
impl Guard {
    fn new() -> Self {
        Self {
            serial: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            last_view: Mutex::new(Instant::now()),
            left: AtomicBool::new(false),
            gave_up: AtomicBool::new(false),
            routine: AtomicBool::new(false),
            ended: Mutex::default(),
            restarted: AtomicBool::new(false),
            needs_person: AtomicBool::new(false),
            helping: AtomicBool::new(false),
            live: Live::default(),
            idle: IDLE,
            pages: Mutex::default(),
        }
    }
    fn seen_within(&self, time: Duration) -> bool {
        self.routine.load(SeqCst) || self.last_view.lock().is_ok_and(|at| at.elapsed() < time)
    }
    /// Somebody sees the screen and can stop what happens there.
    fn fresh(&self) -> bool {
        self.routine.load(SeqCst) || !self.left.load(SeqCst) && self.seen_within(WATCH)
    }
    fn revoke(&self, why: &'static str) {
        self.note_end(why);
        self.serial.fetch_add(1, SeqCst);
        self.ask(Value::Null);
    }
    /// The first reason counts. What follows from it says less.
    fn note_end(&self, why: &'static str) {
        if let Ok(mut ended) = self.ended.lock() {
            ended.entry(self.serial.load(SeqCst)).or_insert(why);
        }
    }
    fn ask(&self, card: Value) {
        self.needs_person.store(card["robot"].is_string(), SeqCst);
        self.helping.store(false, SeqCst);
        self.live.ask(card);
    }
    fn looked(&self) {
        if let Ok(mut at) = self.last_view.lock() {
            *at = Instant::now();
        }
        self.left.store(false, SeqCst);
        self.gave_up.store(false, SeqCst);
    }
}
fn cast(sharp: Option<bool>) -> Value {
    json!({"op":"cast","on":sharp.is_some(),"sharp":sharp == Some(true)})
}
/// The pages worth keeping, few and short enough for the one line that starts a browser.
fn kept(mut addresses: Vec<String>) -> Vec<String> {
    addresses.retain(|url| Action::browser("open", url).validate().is_ok());
    addresses.truncate(super::browser::MAX_BACK);
    addresses
}
/// `again` opens the browser once more after it stopped by itself.
fn run<T: Transport>(transport: T, rx: Receiver<Ticket>, guard: Arc<Guard>, again: impl Fn() -> Result<T>) {
    let mut open = Some(transport);
    let mut restarted: Option<Instant> = None;
    while let Ok(ticket) = rx.recv_timeout(guard.idle) {
        let close = ticket.request["op"] == "stop";
        let agent =
            ticket.request["surface"] == "browser" || ticket.request["surface"] == "desktop";
        // Pictures belong to whoever looks, not to whoever has control.
        let picture = ticket.request["op"] == "cast";
        let mut answer = if guard.closed.load(SeqCst)
            || !picture && ticket.serial != guard.serial.load(SeqCst)
        {
            Err("changed")
        } else if agent && !guard.fresh() {
            Err("away")
        } else {
            open.as_mut().map_or(Err("closed"), |open| open.exchange(&ticket.request))
        };
        // Nothing is started again for a browser that did not even begin.
        let begun = ticket.request["op"].is_string();
        if begun && !close && answer == Err("closed") {
            // The old one has to let go of its profile first.
            drop(open.take());
            if restarted.is_none_or(|at| at.elapsed() > STEADY) {
                restarted = Some(Instant::now());
                open = again().ok();
            }
            if let Some(open) = &mut open {
                if let Some(sharp) = guard.live.wanted() {
                    let _ = open.exchange(&cast(Some(sharp)));
                }
                // The step may have been carried out before the end, so nothing repeats it here.
                guard.restarted.store(!agent, SeqCst);
                guard.live.restarted();
                answer = Err("restarted");
            }
        }
        let over = close || answer == Err("closed");
        if over {
            guard.note_end(if close { ended::CLOSED } else { ended::DIED });
            guard.closed.store(true, SeqCst);
            guard.live.wake();
            drop(open.take());
        }
        let _ = ticket.reply.send(answer);
        if over {
            return;
        }
    }
    let addresses = open.as_mut().and_then(|open| open.exchange(&json!({"op":"addresses"})).ok());
    let addresses = addresses.and_then(|answer| serde_json::from_value(answer["addresses"].clone()).ok());
    if let (Some(addresses), Ok(mut pages)) = (addresses, guard.pages.lock()) {
        *pages = kept(addresses);
    }
    guard.note_end(ended::IDLE);
    guard.closed.store(true, SeqCst);
    guard.live.wake();
}

#[derive(Clone)]
pub(crate) struct Control {
    tx: SyncSender<Ticket>,
    guard: Arc<Guard>,
    serial: u64,
    /// Stop of the turn that uses this control. It ends a wait for the window.
    pub cancel: Arc<AtomicBool>,
    pub desktop: bool,
    pub name: String,
}
#[cfg(test)]
impl Control {
    /// A screen whose page is played by `page`. The second value takes it over.
    pub(crate) fn scripted(mut page: impl FnMut(&Value) -> Value + Send + 'static) -> (Self, impl Fn() + Send + 'static) {
        let guard = Arc::new(Guard::new());
        let (tx, rx) = mpsc::sync_channel::<Ticket>(8);
        std::thread::spawn(move || {
            for ticket in rx {
                let _ = ticket.reply.send(Ok(page(&ticket.request)));
            }
        });
        let owner = guard.clone();
        (Self::of(tx, guard), move || owner.revoke(ended::TAKEN))
    }
    fn of(tx: SyncSender<Ticket>, guard: Arc<Guard>) -> Self {
        Self { tx, guard, serial: 1, cancel: Arc::default(), desktop: false, name: String::new() }
    }
    /// The window with the screen goes away, or somebody sees the screen again.
    pub(crate) fn seen(&self, seen: bool) {
        if seen { self.guard.looked() } else { self.guard.left.store(true, SeqCst) }
    }
}
impl Control {
    /// A screen whose browser gives these answers.
    #[cfg(test)]
    pub(crate) fn answering(answer: impl Fn(&Value) -> Value + Send + 'static) -> Self {
        let (tx, rx) = mpsc::sync_channel::<Ticket>(6);
        std::thread::spawn(move || {
            for ticket in rx {
                let _ = ticket.reply.send(Ok(answer(&ticket.request)));
            }
        });
        Self::of(tx, Arc::new(Guard::new()))
    }
    fn issue(&self, request: Value) -> Result<Value> {
        if self.guard.closed.load(SeqCst) {
            return Err("closed");
        }
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Ticket {
                serial: self.serial,
                request,
                reply,
            })
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => "busy",
                mpsc::TrySendError::Disconnected(_) => "closed",
            })?;
        // Long enough for a browser that hangs, ends and is started again.
        rx.recv_timeout(Duration::from_secs(45))
            .map_err(|_| "closed")?
    }
    fn held(&self) -> bool {
        self.guard.serial.load(SeqCst) == self.serial && !self.guard.closed.load(SeqCst)
    }
    pub fn valid(&self) -> bool {
        self.held() && self.guard.fresh()
    }
    /// Nobody sees the screen now, but the control comes back with the window.
    pub fn away(&self) -> bool {
        self.held() && !self.guard.fresh() && self.guard.seen_within(KEPT)
    }
    /// Why this control ended, in words. None while it is valid or waits for the window.
    pub fn ended(&self) -> Option<&'static str> {
        if self.held() {
            return (!self.guard.seen_within(KEPT)).then_some(ended::UNSEEN);
        }
        let why = self.guard.ended.lock().ok().and_then(|why| why.get(&self.serial).copied());
        Some(why.filter(|why| !why.is_empty()).unwrap_or(ended::CLOSED))
    }
    /// Why the screen closed, when nobody who looks at it did that.
    pub(super) fn closed_by_itself(&self) -> Option<&'static str> {
        self.ended().filter(|why| [ended::DIED, ended::IDLE, ended::SETTINGS].contains(why))
    }
    /// Give a window that is only loaded again a moment to come back.
    fn wait_for_the_window(&self) {
        let begun = Instant::now();
        while self.away() && !self.guard.gave_up.load(SeqCst) && !self.cancel.load(SeqCst) {
            if begun.elapsed() > COMES_BACK {
                self.guard.gave_up.store(true, SeqCst);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    /// Show the step that waits for approval next to the live picture.
    pub fn asking(&self, card: Value) {
        if self.ended().is_none() || card.is_null() {
            self.guard.ask(card);
        }
    }
    pub(super) fn live(&self) -> &Live {
        &self.guard.live
    }
    /// Pictures start with the first viewer and end with the last one.
    pub(super) fn cast(&self, sharp: Option<bool>) {
        for _ in 0..40 {
            match self.issue(cast(sharp)) {
                Err("busy") => std::thread::sleep(Duration::from_millis(100)),
                _ => break,
            }
        }
    }
    pub(super) fn frame(&self, seen: &str) -> Result<Value> {
        self.issue(json!({"op":"frame","frame_id":seen}))
    }
    pub fn act(&self, a: &Action) -> Result<Value> {
        self.wait_for_the_window();
        if self.away() {
            return Err("away");
        }
        if !self.valid()
            || !matches!(a.surface.as_str(), "browser" | "desktop")
            || !self.desktop && a.surface == "desktop"
        {
            return Err("changed");
        }
        a.validate()?;
        if self.guard.helping.load(SeqCst) {
            return Err("busy");
        }
        if matches!(a.op.as_str(), "stop" | "frame" | "cast" | "addresses")
            || matches!(a.op.as_str(), "terminal" | "files" | "windows")
                && (!self.desktop || a.surface != "desktop")
        {
            return Err("request");
        }
        // Opening a page is right in a new browser as well. Anything else meant the old pages.
        if self.guard.restarted.swap(false, SeqCst) && a.op != "open" {
            return Err("restarted");
        }
        let request = serde_json::to_value(a).map_err(|_| "request")?;
        let result = match self.issue(request.clone()) {
            // The window went away before the step began, so nothing was done.
            Err("away") => {
                self.wait_for_the_window();
                self.issue(request)?
            }
            other => other?,
        };
        // Nothing of a page leaves after control ended. A step that was
        // carried out just before that is still reported as done.
        if !self.valid() && result != json!({"ok":true}) {
            self.wait_for_the_window();
            if !self.valid() {
                return Err(if self.away() { "away" } else { "changed" });
            }
        }
        Ok(result)
    }
}

struct Session {
    key: String,
    rev: i64,
    // Empty while the person controls the screen.
    thread: String,
    control: Control,
    ready: bool,
    // When the owner last clicked or typed here.
    touched: Option<Instant>,
    // Whether the helper sends pictures on its own.
    live: bool,
}
impl Drop for Session {
    fn drop(&mut self) {
        self.control.guard.revoke(ended::CLOSED);
        self.control.guard.closed.store(true, SeqCst);
        self.control.guard.live.wake();
        let (reply, _) = mpsc::sync_channel(1);
        let _ = self.control.tx.try_send(Ticket {
            serial: 0,
            request: json!({"op":"stop"}),
            reply,
        });
    }
}
impl Session {
    fn release(&mut self, why: &'static str) {
        self.control.guard.routine.store(false, SeqCst);
        // Whoever comes next knows nothing of the pages that are gone.
        self.control.guard.restarted.store(false, SeqCst);
        self.control.guard.revoke(why);
        self.thread.clear();
        self.control.serial = self.control.guard.serial.load(SeqCst);
        self.key = uuid::Uuid::new_v4().simple().to_string();
    }
    /// Take the control from a chat that nobody watched for too long. Every way back to the
    /// screen comes through here first, so a late look never brings it back.
    fn expire(&mut self) {
        if !self.thread.is_empty() && !self.control.guard.seen_within(KEPT) {
            self.release(ended::UNSEEN);
        }
    }
    fn status(&self) -> Value {
        json!({"active":true,"session":self.key,"ready":self.ready,"thread":self.thread,
            "desktop":self.control.desktop,"machine":self.control.name,
            "routine":self.control.guard.routine.load(SeqCst),
            "helping":self.control.guard.helping.load(SeqCst)})
    }
}
/// Screen control lent to one routine run. Dropping it hands the screen
/// back, or closes it when the run had to open it.
pub(crate) struct Lease {
    hub: Hub,
    id: String,
    key: String,
    opened: bool,
    pub control: Control,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let Ok(mut map) = self.hub.0.lock() else {
            return;
        };
        // A different key means the owner took over. Leave their screen open.
        let Some(session) = map.get_mut(&self.id).filter(|s| s.key == self.key) else {
            return;
        };
        if self.opened {
            map.remove(&self.id);
        } else {
            session.release(ended::ROUTINE_DONE);
        }
    }
}

/// The last browser of each agent and the profile it had.
type Last = Arc<Mutex<HashMap<String, (String, Arc<Guard>)>>>;

#[derive(Clone, Default)]
pub(crate) struct Hub(Arc<Mutex<BTreeMap<String, Session>>>, SignIns, Last);
impl Hub {
    /// Lend this agent's screen to a routine run. The run gets its own tab
    /// when the screen is already open.
    pub fn lend(&self, db: &EvaDb, id: &str, p: &Preferences, thread: &str) -> Result<Lease> {
        if self.1.open(id) {
            return Err("signing_in");
        }
        self.lend_with(id, p, thread, opener(db, p))
    }
    fn lend_with(
        &self,
        id: &str,
        p: &Preferences,
        thread: &str,
        open: impl Fn() -> Result<Command> + Send + 'static,
    ) -> Result<Lease> {
        if p.archived || p.options.screen == Screen::Off || thread.is_empty() {
            return Err("off");
        }
        let running = {
            let mut map = self.0.lock().map_err(|_| "busy")?;
            map.retain(|_, s| !s.control.guard.closed.load(SeqCst));
            if map.get(id).is_some_and(|s| s.rev != p.revision) {
                map.remove(id);
            }
            map.get(id).map(|s| {
                let in_use = !s.ready
                    || !s.thread.is_empty() && s.control.guard.seen_within(KEPT)
                    || s.touched.is_some_and(|at| at.elapsed() < HANDS_ON);
                !in_use
            })
        };
        if running == Some(false) {
            return Err("in_use");
        }
        if running.is_none() {
            self.start(id, p, true, open)?;
        }
        let lease = {
            let mut map = self.0.lock().map_err(|_| "busy")?;
            let s = map.get_mut(id).filter(|s| s.ready).ok_or("changed")?;
            s.release(ended::ROUTINE);
            s.thread = thread.to_owned();
            s.control.guard.routine.store(true, SeqCst);
            Lease {
                hub: self.clone(),
                id: id.to_owned(),
                key: s.key.clone(),
                opened: running.is_none(),
                control: s.control.clone(),
            }
        };
        if !lease.opened {
            match lease.control.act(&Action::browser("new", "")) {
                // A browser that was started again right now is as good as a new tab.
                Ok(_) | Err("restarted") => {}
                Err(code) => return Err(code),
            }
        }
        Ok(lease)
    }
    /// Whether the person is signing in for this agent right now.
    pub fn signing_in(&self, id: &str) -> bool {
        self.1.open(id)
    }
    /// The pages this agent's browser had when it ended because nobody used it.
    fn pages(&self, id: &str, p: &Preferences) -> Vec<String> {
        let last = self.2.lock().ok().and_then(|last| last.get(id).cloned());
        let guard = last.filter(|(profile, _)| *profile == p.profile_id).map(|(_, guard)| guard);
        guard.and_then(|guard| guard.pages.lock().ok().map(|pages| pages.clone())).unwrap_or_default()
    }
    pub fn invalidate(&self, id: &str) {
        if let Ok(mut last) = self.2.lock() {
            last.remove(id);
        }
        if let Ok(mut map) = self.0.lock() {
            if let Some(mut session) = map.remove(id) {
                session.release(ended::SETTINGS);
            }
        }
    }
    pub fn for_thread(&self, id: &str, thread: &str, revision: i64) -> Option<Control> {
        let mut map = self.0.lock().ok()?;
        let session = map.get_mut(id)?;
        if let Some(why) = session.control.ended() {
            session.release(why);
            return None;
        }
        (session.ready
            && !thread.is_empty()
            && session.thread == thread
            && revision == session.rev
            && !session.control.guard.routine.load(SeqCst))
        .then(|| session.control.clone())
    }
    /// The screen beside this chat: its control when the chat has it, or nothing inside when the
    /// person looks at the screen and has it themselves.
    pub fn beside(&self, id: &str, thread: &str, revision: i64) -> Option<Option<Control>> {
        let control = self.for_thread(id, thread, revision);
        let mine = |s: &Session| s.ready && s.thread.is_empty() && s.control.valid();
        (control.is_some() || self.0.lock().ok()?.get(id).is_some_and(mine)).then_some(control)
    }
    /// `browser` is the command that opens it, also after it stopped by itself.
    /// The pages of its last time are open in it from the start. A `routine` begins with an empty
    /// page, and those pages go on waiting for the person.
    fn start(&self, id: &str, p: &Preferences, routine: bool, browser: impl Fn() -> Result<Command> + Send + 'static) -> Result<Value> {
        let (tx, rx) = mpsc::sync_channel(6);
        let (pages, waiting) = if routine { (Vec::new(), self.pages(id, p)) } else { (self.pages(id, p), Vec::new()) };
        let guard = Arc::new(Guard { pages: Mutex::new(waiting), ..Guard::new() });
        let desktop = p.options.screen == Screen::Desktop;
        let control = Control {
            tx,
            guard: guard.clone(),
            serial: 1,
            cancel: Arc::default(),
            desktop,
            name: p.options.machine.clone(),
        };
        let entry = Session {
            key: uuid::Uuid::new_v4().simple().to_string(),
            rev: p.revision,
            thread: String::new(),
            control: control.clone(),
            ready: false,
            touched: None,
            live: false,
        };
        let key = entry.key.clone();
        {
            let mut map = self.0.lock().map_err(|_| "busy")?;
            map.retain(|_, s| !s.control.guard.closed.load(SeqCst));
            if let Some(s) = map.get(id) {
                return Ok(s.status());
            }
            if map.len() >= 8 {
                return Err("busy");
            }
            map.insert(id.to_owned(), entry);
        }
        let live = control.live().clone();
        let first = json!(Start { id: p.profile_id.clone(), desktop, keep: p.options.keep_signins, pages });
        let connect = move || Worker::connect(browser()?, live.clone());
        let open = || {
            let worker = connect()?;
            // After a crash the pages are gone, as the chat reads. Older ones would only confuse.
            let mut begin = first.clone();
            begin.as_object_mut().map(|begin| begin.remove("pages"));
            let again = move || {
                let mut worker = connect()?;
                worker.exchange(&begin)?;
                Ok(worker)
            };
            std::thread::Builder::new()
                .name("agent-screen".into())
                .spawn(move || run(worker, rx, guard, again))
                .map_err(|_| "unavailable")?;
            let answer = control.issue(first)?;
            if answer["desktop"] != desktop
                || answer["width"] != super::WIDTH
                || answer["height"] != super::HEIGHT
            {
                return Err("closed");
            }
            // The version numbers can be the same all the same.
            if answer["language"] != super::LANGUAGE {
                return Err("helper");
            }
            Ok(answer["live"] == true)
        };
        let outcome = open();
        let mut map = self.0.lock().map_err(|_| "busy")?;
        let s = map.get_mut(id).filter(|s| s.key == key).ok_or("changed")?;
        s.live = match outcome {
            Ok(live) => live,
            Err(e) => {
                map.remove(id);
                return Err(if e == "closed" && !p.options.machine.is_empty() {
                    "remote"
                } else {
                    e
                });
            }
        };
        s.ready = true;
        let status = s.status();
        if let Ok(mut last) = self.2.lock() {
            last.insert(id.to_owned(), (p.profile_id.clone(), control.guard.clone()));
        }
        Ok(status)
    }
    /// Close a screen that nothing uses, so the sign-in window can take its profile.
    fn close_idle(&self, id: &str) -> Result<()> {
        let control = {
            let mut map = self.0.lock().map_err(|_| "busy")?;
            map.retain(|_, s| !s.control.guard.closed.load(SeqCst));
            let Some(s) = map.get_mut(id) else {
                return Ok(());
            };
            if !s.ready || !s.thread.is_empty() && s.control.valid() {
                return Err("in_use");
            }
            s.release(ended::SIGN_IN);
            s.ready = false;
            s.control.clone()
        };
        // The answer comes once the browser has ended and let go of the profile.
        let _ = control.issue(json!({"op":"stop"}));
        self.invalidate(id);
        Ok(())
    }
    /// The screen a viewer may follow, checked again for every picture.
    pub(super) fn viewed(&self, id: &str, key: &str) -> Option<(Control, bool)> {
        let map = self.0.lock().ok()?;
        map.get(id)
            .filter(|s| s.key == key && s.ready && !s.control.guard.closed.load(SeqCst))
            .map(|s| (s.control.clone(), s.live))
    }
    pub(super) fn begin_view(&self, id: &str, key: &str) -> Result<(Control, bool)> {
        if let Some(s) = self.0.lock().map_err(|_| "busy")?.get_mut(id) {
            s.expire();
        }
        let view = self.viewed(id, key).ok_or("changed")?;
        view.0.guard.looked();
        Ok(view)
    }
    /// Open the sign-in window for these sites, as the Sign in button does.
    pub(crate) fn sign_in(&self, db: &EvaDb, id: &str, revision: i64, sites: Vec<String>) -> Result<Value> {
        self.act(db, id, Request { op: "sign_in".into(), revision, sites, ..Default::default() })
    }
    /// Carry out a request, note it and keep the steps of the setup up to date.
    fn act(&self, db: &EvaDb, id: &str, body: Request) -> Result<Value> {
        let action = body.op.clone();
        let result = self.request(db, id, body);
        if let Ok(answer) = &result {
            if matches!(action.as_str(), "sign_in" | "signed_in") {
                agent_spaces::steps::window(db, id, answer);
            }
            if matches!(action.as_str(), "open" | "start" | "grant" | "take" | "help" | "stop" | "sign_in" | "signed_in") {
                db.append_audit("local-owner", "agent_screen", &format!("agent={id} action={action}"));
            }
        }
        result
    }
    fn request(&self, db: &EvaDb, id: &str, body: Request) -> Result<Value> {
        if body.op == "open" {
            return self.open(db, id, &body.thread);
        }
        let prefs = agent_spaces::load(db, id).map_err(|_| "changed")?;
        let p = prefs
            .as_ref()
            .filter(|p| !p.archived && p.options.screen != Screen::Off);
        if body.op == "start" {
            let p = p.ok_or("off")?;
            if !db.get_dot(id).ok().flatten().is_some_and(|d| d.enabled)
                || body.revision != p.revision
            {
                return Err("changed");
            }
            self.1.finish(id);
            return self.start(id, p, false, opener(db, p));
        }
        if body.op == "sign_in" {
            let p = p.ok_or("off")?;
            let sites = sites::wanted(db, id, &body.sites, self.1.open(id))?;
            let doors = sites::doors(&sites);
            let addresses: Vec<_> = doors.iter().map(String::as_str).collect();
            self.close_idle(id)?;
            self.1.begin(id, p, &db.data_dir(), &addresses)?;
            return Ok(json!({"active":false,"signing_in":true,"sites":sites::opened(db, id, &sites)}));
        }
        if body.op == "signed_in" {
            let sites = sites::wanted(db, id, &body.sites, self.1.open(id))?;
            self.1.finish(id);
            let seen = if sites.is_empty() {
                Vec::new()
            } else {
                let lease = self.lend(db, id, p.ok_or("off")?, "sign-in check")?;
                sites::check(db, id, &sites, &lease.control)
            };
            return Ok(json!({"active":false,"signing_in":false,"sites":seen}));
        }
        let mut map = self.0.lock().map_err(|_| "busy")?;
        if map.get(id).is_some_and(|s| {
            s.control.guard.closed.load(SeqCst) || p.is_none_or(|p| p.revision != s.rev)
        }) {
            map.remove(id);
        }
        let Some(s) = map.get_mut(id) else {
            return if body.op == "status" {
                drop(map);
                let window = self.1.open(id);
                Ok(json!({"active":false,"signing_in":window,"sites":sites::known(db, id, window)}))
            } else {
                Err("closed")
            };
        };
        s.expire();
        if body.op == "status" {
            return Ok(s.status());
        }
        if s.key != body.session || !s.ready {
            return Err("changed");
        }
        let request = match body.op.as_str() {
            "take" => {
                s.release(ended::TAKEN);
                return Ok(s.status());
            }
            // The window goes away. That takes nothing over: a page that is loaded again, and a
            // chat that still answers, keep the control and wait for somebody who sees the screen.
            "leave" => {
                if s.thread.is_empty() || s.control.guard.routine.load(SeqCst) {
                    return Ok(s.status());
                }
                if body.back || crate::activity::running_threads(id).contains(&s.thread) {
                    s.control.guard.left.store(true, SeqCst);
                } else {
                    s.release(ended::LEFT);
                }
                return Ok(s.status());
            }
            // The person answers a check on the page. The agent keeps control and waits.
            "help" => {
                if !s.control.guard.needs_person.load(SeqCst) {
                    return Err("changed");
                }
                s.control.guard.helping.store(true, SeqCst);
                return Ok(s.status());
            }
            "grant" => {
                let thread = open::chat(db, id, &body.thread)?;
                if !s.thread.is_empty() || !s.control.valid() {
                    return Err("changed");
                }
                s.release("");
                s.thread = thread;
                return Ok(s.status());
            }
            // A viewer is still here. This also keeps the screen from closing.
            "look" => {
                s.control.guard.looked();
                json!({"op":"tabs"})
            }
            "frame" => {
                s.control.guard.looked();
                if !body.frame_id.is_empty() && !valid_frame_id(&body.frame_id) {
                    return Err("request");
                }
                json!({"op":"frame","frame_id":body.frame_id})
            }
            "input" if s.thread.is_empty() || s.control.guard.helping.load(SeqCst) => {
                let action = body.action.ok_or("request")?;
                action.validate()?;
                if !action.surface.is_empty() || !BY_HAND.contains(&action.op.as_str()) {
                    return Err("request");
                }
                s.touched = Some(Instant::now());
                serde_json::to_value(action).map_err(|_| "request")?
            }
            "stop" => {
                s.release(ended::STOPPED);
                s.ready = false;
                json!({"op":"stop"})
            }
            _ => return Err("changed"),
        };
        let control = s.control.clone();
        let original_key = s.key.clone();
        drop(map);
        let answer = control.issue(request);
        let mut map = self.0.lock().map_err(|_| "busy")?;
        if body.op == "stop" {
            // Another window may have found it closed and removed it already. Removing it also
            // ends a browser that was too busy to answer.
            if map.get(id).is_some_and(|s| s.key == original_key) {
                map.remove(id);
            }
            return Ok(json!({"active":false}));
        }
        let mut response = answer?;
        let s = map
            .get(id)
            .filter(|s| s.key == original_key)
            .ok_or("changed")?;
        if body.op == "frame" {
            response["active"] = json!(true);
            response["thread"] = json!(s.thread);
            response["routine"] = json!(s.control.guard.routine.load(SeqCst));
        }
        Ok(response)
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Request {
    op: String,
    session: String,
    thread: String,
    revision: i64,
    frame_id: String,
    /// For leave: the page is only loaded again or closed for now.
    back: bool,
    /// The view is large enough to show twice the pixels.
    sharp: bool,
    action: Option<Action>,
    /// For the sign-in window: hosts or addresses, the first one in front.
    sites: Vec<String>,
}

pub(crate) fn explanation(code: &str) -> &'static str {
    match code {
        "changed" => "Control has changed. Check the screen before continuing.",
        "away" => "Nobody can see the screen now, so nothing was done there.",
        "restarted" => "The browser stopped and Eva started it again. The pages that were open are gone. Open the page again.",
        "off" => "Turn on a browser or Linux desktop in this agent’s settings.",
        "folder" => "The browser folder must be private and belong to this user.",
        "chrome" => "No browser can start there. Install Chrome, Edge or Chromium. On a Mac get Eva’s small browser: under Settings, Health checks, or with `eva doctor small-browser --fix`.",
        "computer" => "Choose a saved Linux computer or Mac under Computers.",
        "remote" => "Check SSH and install the matching Eva screen helper on the other computer.",
        "display" => {
            "A Linux desktop needs Chromium, Xvfb, xauth, dbus-run-session and Xfwm4 or Openbox."
        }
        "app" => "Install Thunar or Xfce Terminal on the Linux computer.",
        "key" => "This key is unavailable on the virtual keyboard.",
        "thread" => "Open a chat with this agent first.",
        "in_use" => "This agent's screen is in use. Close it or wait, then try again.",
        "answering" => "Wait until this agent has finished its answer, then press again.",
        "signing_in" => "A sign-in window is open for this agent. Finish there first.",
        "keep" => "Turn on Keep sign-ins in this agent's settings first.",
        "elsewhere" => "Sign in from the computer that runs this agent's browser.",
        "window" => "This computer has no desktop session to show a browser window.",
        "no window" => "You sign in for an agent in an ordinary browser window. Install Google Chrome, Chromium or Microsoft Edge on this computer. On a Mac you can also let Eva get a browser for signing in when she offers it. Then open the site again.",
        "window busy" => "The sign-in window does not answer. Close it, then open the site again.",
        "site" => "Only public websites can be opened here, for example mail.example.com.",
        "sites" => "Open up to 8 sites at a time.",
        "sandbox" => "Screens are unavailable to agents in sandboxed projects.",
        "busy" => "The screen is busy. Close unused screens and try again.",
        "point" => "Choose a point inside the screen.",
        "tab" => "The tab closed. Choose a visible tab.",
        "url" => "Use an HTTP or HTTPS address without credentials.",
        "page" => "The page could not complete that action. Check the active tab.",
        "request" => "Choose a supported screen action.",
        "closed" => "The screen closed. Start it again to reconnect.",
        "slow" => "The page is not answering. Reload it or open another address.",
        "dialog" => "The page asks a question. Answer it first.",
        "no question" => "The page asks nothing right now.",
        "helper" => "The screen helper on the other computer does not fit this Eva. Open Computers, choose Screen setup for that computer and follow it there.",
        _ => "Could not start the screen on this computer.",
    }
}

pub(crate) async fn handle(
    State(st): State<AppState>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    body: std::result::Result<Json<Request>, JsonRejection>,
) -> Response {
    if let Err(e) = crate::check_cf_access(&st.cfg, &headers) {
        return e.into_response();
    }
    if !agent_spaces::same_desktop(peer, &headers) {
        return (
            StatusCode::FORBIDDEN,
            Json(
                json!({"error":"Open Eva directly on the computer running it to control screens."}),
            ),
        )
            .into_response();
    }
    let Ok(Json(body)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":explanation("request")})),
        )
            .into_response();
    };
    if body.op == "watch" {
        let view = st.db.screens.begin_view(&id, &body.session);
        return match view {
            Ok((control, live)) => {
                super::live::stream(st.db.screens.clone(), id, body.session, control, live, body.sharp)
            }
            Err(code) => refused(code),
        };
    }
    let result = tokio::task::spawn_blocking(move || st.db.screens.act(&st.db, &id, body))
    .await
    .unwrap_or(Err("closed"));
    match result {
        Ok(data) => ([("Cache-Control", "no-store")], Json(data)).into_response(),
        Err(code) => refused(code),
    }
}

fn refused(code: &str) -> Response {
    let body = json!({"error":explanation(code),"code":code});
    (
        StatusCode::CONFLICT,
        [("Cache-Control", "no-store")],
        Json(body),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    mod open;
    mod returns;

    #[test]
    fn screen_transport_preserves_png_and_jpeg_cache_hits_only_for_the_viewer() {
        for format in ["png", "jpeg"] {
            let mut cache = super::super::FrameCache::default();
            let mut frame = |seen: &str, data: u8| {
                let request = json!({"op":"frame", "frame_id":seen});
                let mut reply = json!({"ok":true, "format":format, "tabs":[],
                    "thread":"not-local", "session":"not-local", "active":false});
                cache
                    .attach(&mut reply, seen, vec![data], |_| Ok("pixels".into()))
                    .unwrap();
                screen_fields(&request, reply).unwrap()
            };
            let first = frame("", 1);
            let id = first["frame_id"].as_str().unwrap();
            assert!(valid_frame_id(id));
            assert_eq!(
                first,
                json!({"ok":true, "format":format, "tabs":[],
                "image":"pixels", "frame_id":id})
            );
            assert_eq!(
                frame(id, 1),
                json!({"ok":true, "format":format, "tabs":[],
                "unchanged":true, "frame_id":id})
            );
            assert_eq!(frame("", 1), first);
            let next = frame(id, 2);
            assert_ne!(next["frame_id"], id);
            assert_eq!(next["image"], "pixels");
            assert_eq!(frame(id, 2), next);
        }
    }

    #[test]
    fn screen_transport_rejects_stale_frames_and_keeps_control_local() {
        let id = "a".repeat(32);
        let frame = json!({"op":"frame","frame_id":id});
        let stale = json!({"ok":true,"frame_id":"b".repeat(32),"unchanged":true});
        assert_eq!(screen_fields(&frame, stale), Err("page"));
        let invalid = json!({"ok":true,"image":"pixels","format":"svg","frame_id":"!",
            "unchanged":true,"session":"not-local"});
        assert_eq!(
            screen_fields(&frame, invalid).unwrap(),
            json!({"ok":true,"image":"pixels"})
        );
        let old = json!({"ok":true,"image":"pixels"});
        assert_eq!(screen_fields(&frame, old.clone()).unwrap(), old);
        let observe = json!({"op":"observe"});
        let reply = json!({"ok":true,"text":"page","format":"png","image":"pixels",
            "frame_id":id,"unchanged":true,"thread":"not-local","active":true});
        assert_eq!(
            screen_fields(&observe, reply).unwrap(),
            json!({"ok":true,"text":"page"})
        );
    }

    struct Count(Arc<AtomicUsize>);
    impl Transport for Count {
        fn exchange(&mut self, data: &Value) -> Result<Value> {
            self.0.fetch_add(1, SeqCst);
            Ok(data.clone())
        }
    }
    fn setup() -> (Hub, Control, Receiver<Ticket>) {
        let (tx, rx) = mpsc::sync_channel(6);
        let control = Control::of(tx, Arc::new(Guard::new()));
        let hub = Hub::default();
        hub.0.lock().unwrap().insert(
            "profile".into(),
            Session {
                key: "old".into(),
                rev: 4,
                thread: "one".into(),
                control: control.clone(),
                ready: true,
                touched: None,
                live: true,
            },
        );
        (hub, control, rx)
    }
    fn post(control: &Control) -> Receiver<Result<Value>> {
        let (reply, rx) = mpsc::sync_channel(1);
        control
            .tx
            .try_send(Ticket {
                serial: control.serial,
                request: json!({"op":"click","surface":"browser"}),
                reply,
            })
            .unwrap();
        rx
    }
    #[test]
    fn takeover_invalidates_queued_clicks_and_pending_approvals() {
        let (hub, control, rx) = setup();
        let hits = Arc::new(AtomicUsize::new(0));
        let queued = post(&control);
        let tool = hub.for_thread("profile", "one", 4).unwrap();
        assert!(hub.for_thread("profile", "two", 4).is_none());
        assert!(hub.for_thread("profile", "one", 3).is_none());
        assert!(hub.for_thread("other", "one", 4).is_none());
        {
            let mut list = hub.0.lock().unwrap();
            let entry = list.get_mut("profile").unwrap();
            entry.release(ended::TAKEN);
            assert!(entry.thread.is_empty());
            assert_ne!(entry.key, "old");
        }
        let count = Count(hits.clone());
        let guard = control.guard.clone();
        let task = std::thread::spawn(move || run(count, rx, guard, || Err("unavailable")));
        assert_eq!(
            queued.recv_timeout(Duration::from_secs(3)).unwrap(),
            Err("changed")
        );
        assert!(!tool.valid());
        assert_eq!(
            tool.act(&Action {
                op: "observe".into(),
                surface: "browser".into(),
                ..Default::default()
            }),
            Err("changed")
        );
        hub.invalidate("profile");
        task.join().unwrap();
        assert_eq!(hits.load(SeqCst), 0);
    }
    #[test]
    fn expiry_disarms_tools_and_showing_a_frame_cannot_restore_an_old_grant() {
        let (hub, control, rx) = setup();
        let hits = Arc::new(AtomicUsize::new(0));
        let stale = post(&control);
        *control.guard.last_view.lock().unwrap() = Instant::now() - KEPT;
        let guard = control.guard.clone();
        let counter = Count(hits.clone());
        let task = std::thread::spawn(move || run(counter, rx, guard, || Err("unavailable")));
        assert_eq!(
            stale.recv_timeout(Duration::from_secs(3)).unwrap(),
            Err("away")
        );
        assert!(hub.for_thread("profile", "one", 4).is_none());
        *control.guard.last_view.lock().unwrap() = Instant::now();
        assert!(!control.valid());
        assert!(hub.for_thread("profile", "one", 4).is_none());
        hub.invalidate("profile");
        task.join().unwrap();
        assert_eq!(hits.load(SeqCst), 0);
    }
    #[test]
    fn private_screen_never_exposes_frame_or_desktop_as_a_model_tool() {
        let (hub, control, _rx) = setup();
        for (op, surface) in [
            ("frame", "browser"),
            ("terminal", "desktop"),
            ("files", "browser"),
            ("stop", "browser"),
        ] {
            assert!(control
                .act(&Action {
                    op: op.into(),
                    surface: surface.into(),
                    ..Default::default()
                })
                .is_err());
        }
        hub.invalidate("profile");
        assert!(!control.valid());
    }

    /// A browser that needs a moment to close.
    struct SlowToClose(Receiver<()>);
    impl Transport for SlowToClose {
        fn exchange(&mut self, _: &Value) -> Result<Value> {
            Ok(json!({"ok":true}))
        }
    }
    impl Drop for SlowToClose {
        fn drop(&mut self) {
            let _ = self.0.recv_timeout(Duration::from_secs(5));
        }
    }
    /// A second window that asks for the screen while it closes must not make Stop look refused.
    #[test]
    fn stopping_the_screen_works_while_another_window_looks() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        db.open_conn().unwrap().execute(
            "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('profile',4,'key',1,0,?1)",
            [json!({"screen":"browser"}).to_string()],
        ).unwrap();
        let (hub, control, rx) = setup();
        let (close, closing) = mpsc::channel();
        let guard = control.guard.clone();
        std::thread::spawn(move || run(SlowToClose(closing), rx, guard, || Err("unavailable")));
        let ask = |op: &str, session: &str| {
            hub.request(&db, "profile", Request { op: op.into(), session: session.into(), ..Default::default() })
        };
        std::thread::scope(|threads| {
            let stopped = threads.spawn(|| ask("stop", "old"));
            while !control.guard.closed.load(SeqCst) {
                std::thread::yield_now();
            }
            assert_eq!(ask("status", "").unwrap()["active"], false);
            close.send(()).unwrap();
            assert_eq!(stopped.join().unwrap().unwrap()["active"], false);
        });
        // A browser that is too busy to answer is given up, so the person can start a new one.
        let (hub, control, _rx) = setup();
        let _waiting: Vec<_> = (0..6).map(|_| post(&control)).collect();
        let stop = Request { op: "stop".into(), session: "old".into(), ..Default::default() };
        assert_eq!(hub.request(&db, "profile", stop).unwrap()["active"], false);
        assert!(hub.0.lock().unwrap().is_empty() && control.guard.closed.load(SeqCst));
    }

    /// The person answers a check on the page while the agent waits. Nobody gets the screen
    /// for any other card, and the agent has it back as soon as the card is answered.
    #[test]
    fn a_person_helps_only_while_the_agent_waits_for_one() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        db.open_conn().unwrap().execute(
            "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('profile',4,'key',1,0,?1)",
            [json!({"screen":"browser"}).to_string()],
        ).unwrap();
        let (hub, control, rx) = setup();
        let hits = Arc::new(AtomicUsize::new(0));
        let (count, guard) = (Count(hits.clone()), control.guard.clone());
        std::thread::spawn(move || run(count, rx, guard, || Err("unavailable")));
        let ask = |op: &str, action: Option<Action>| {
            hub.request(&db, "profile", Request { op: op.into(), session: "old".into(), action, ..Default::default() })
        };
        let click = || Some(Action { op: "click".into(), x: Some(4), y: Some(4), ..Default::default() });
        control.asking(json!({"id":"card","title":"Click Next"}));
        assert_eq!(ask("help", None), Err("changed"));
        assert_eq!(ask("input", click()), Err("changed"));

        control.asking(json!({"id":"card","title":"A person","robot":"reCAPTCHA"}));
        assert_eq!(ask("status", None).unwrap()["helping"], false);
        assert_eq!(ask("input", click()), Err("changed"));
        let helping = ask("help", None).unwrap();
        assert_eq!((&helping["helping"], &helping["thread"]), (&json!(true), &json!("one")));
        ask("input", click()).unwrap();
        assert_eq!(control.act(&Action::browser("observe", "")), Err("busy"));

        control.asking(Value::Null);
        assert!(control.valid(), "the agent keeps the screen");
        assert_eq!(ask("input", click()), Err("changed"));
        control.act(&Action::browser("observe", "")).unwrap();
        assert_eq!(hits.load(SeqCst), 2);
    }

    #[test]
    fn a_sign_in_waits_for_an_agent_that_uses_the_screen_and_takes_only_public_sites() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        db.open_conn().unwrap().execute(
            "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES('profile',4,'key',1,0,?1)",
            [json!({"screen":"browser"}).to_string()],
        ).unwrap();
        let (hub, _control, _rx) = setup();
        let ask = |op: &str, sites: &[&str]| {
            let sites = sites.iter().map(|site| site.to_string()).collect();
            hub.request(&db, "profile", Request { op: op.into(), sites, ..Default::default() })
        };
        assert_eq!(ask("sign_in", &["router.local", "192.0.2.10"]), Err("site"));
        assert_eq!(ask("sign_in", &["example.com"; 9]), Err("sites"));
        assert_eq!(ask("sign_in", &["mail.example.com"]), Err("in_use"));
        hub.invalidate("profile");
        assert_eq!(ask("status", &[]).unwrap()["sites"], json!([]));

        // What a site said stays known, for the setup card and the Screen tab.
        sites::seen_at_work(&db, "profile", "mail.example.com", true);
        sites::opened(&db, "profile", &sites::wanted(&db, "profile", &["chat.example.com".into()], false).unwrap());
        let known = ask("status", &[]).unwrap()["sites"].clone();
        let state = |at: usize| (known[at]["host"].as_str().unwrap(), known[at]["state"].as_str().unwrap());
        assert_eq!((state(0), state(1)), (("mail.example.com", "asks"), ("chat.example.com", "unknown")));
        // Without names, a request is about the sites that still need a sign-in.
        assert_eq!(sites::wanted(&db, "profile", &[], false).unwrap().len(), 2);
    }

    fn profile(rev: i64) -> Preferences {
        let mut options = agent_spaces::Options::default();
        options.screen = Screen::Browser;
        Preferences {
            revision: rev,
            profile_id: "a".repeat(32),
            custom: true,
            archived: false,
            options,
        }
    }
    #[test]
    fn a_routine_borrows_an_idle_screen_without_a_viewer_and_hands_it_back() {
        let (hub, control, rx) = setup();
        let hits = Arc::new(AtomicUsize::new(0));
        let never = || -> Result<Command> { panic!("the open screen should be reused") };
        // A chat is using it.
        assert!(matches!(
            hub.lend_with("profile", &profile(4), "daily", never),
            Err("in_use")
        ));
        // The owner is clicking.
        {
            let mut map = hub.0.lock().unwrap();
            let s = map.get_mut("profile").unwrap();
            s.release("");
            s.touched = Some(Instant::now());
        }
        assert!(matches!(
            hub.lend_with("profile", &profile(4), "daily", never),
            Err("in_use")
        ));
        hub.0.lock().unwrap().get_mut("profile").unwrap().touched = None;
        let guard = control.guard.clone();
        let count = Count(hits.clone());
        let task = std::thread::spawn(move || run(count, rx, guard, || Err("unavailable")));
        let lease = hub
            .lend_with("profile", &profile(4), "daily", never)
            .unwrap();
        // Only the new tab so far. It keeps working with nobody watching.
        assert_eq!(hits.load(SeqCst), 1);
        *control.guard.last_view.lock().unwrap() = Instant::now() - WATCH;
        assert!(lease.control.valid());
        // A chat in the same thread cannot reach the routine's screen.
        assert!(hub.for_thread("profile", "daily", 4).is_none());
        let held = lease.control.clone();
        drop(lease);
        assert!(!held.valid());
        let map = hub.0.lock().unwrap();
        assert!(map["profile"].thread.is_empty());
        assert!(!map["profile"].control.guard.routine.load(SeqCst));
        drop(map);
        hub.invalidate("profile");
        task.join().unwrap();
    }
    #[test]
    fn taking_over_stops_a_routine_and_keeps_the_owners_screen() {
        let (hub, control, rx) = setup();
        hub.0.lock().unwrap().get_mut("profile").unwrap().release(ended::TAKEN);
        let guard = control.guard.clone();
        let task = std::thread::spawn(move || run(Count(Default::default()), rx, guard, || Err("unavailable")));
        let lease = hub
            .lend_with("profile", &profile(4), "daily", || Err("unavailable"))
            .unwrap();
        hub.0.lock().unwrap().get_mut("profile").unwrap().release(ended::TAKEN);
        assert!(!lease.control.valid());
        drop(lease);
        assert!(hub.0.lock().unwrap().contains_key("profile"));
        hub.invalidate("profile");
        task.join().unwrap();
    }
}
