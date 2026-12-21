//! Only direct owner requests can start a screen or give a thread control.
//! Both human and agent input carry a generation, checked again at the head
//! of the queue. Taking over invalidates pending clicks and pending approvals.
use super::{Action, ChildGuard, Result, Start};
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
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::SocketAddr;
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    mpsc::{self, Receiver, SyncSender},
    Arc, Mutex,
};
use std::time::{Duration, Instant};

const IDLE: Duration = Duration::from_secs(15 * 60);
const WATCH: Duration = Duration::from_secs(35);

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
        remote.arg(r#"exec env EVA_HOME="$HOME/.local/share/eva-screens" "$HOME/.local/lib/eva/screen/eva-d" screen-host"#);
        return Ok(remote);
    }
    let mut cmd = Command::new(std::env::current_exe().map_err(|_| "unavailable")?);
    cmd.arg("screen-host").env("EVA_HOME", db.data_dir());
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

trait Transport: Send {
    fn exchange(&mut self, data: &Value) -> Result<Value>;
}
struct Worker {
    child: ChildGuard,
    input: Option<ChildStdin>,
    replies: Receiver<Value>,
}
impl Worker {
    fn connect(mut cmd: Command) -> Result<Self> {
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
                    if !msg["ok"].is_boolean() || send.send(msg).is_err() {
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
fn valid_frame_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

// Only the viewer gets picture data. The helper can omit the picture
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
            "desktop" | "temporary" | "width" | "height" | "tabs" | "controls" | "text"
            | "page" | "windows" | "ok" => true,
            _ => false,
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
}
impl Guard {
    fn new() -> Self {
        Self {
            serial: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            last_view: Mutex::new(Instant::now()),
        }
    }
    fn fresh(&self) -> bool {
        self.last_view.lock().is_ok_and(|at| at.elapsed() < WATCH)
    }
    fn revoke(&self) {
        self.serial.fetch_add(1, SeqCst);
    }
}
fn run(mut transport: impl Transport, rx: Receiver<Ticket>, guard: Arc<Guard>) {
    while let Ok(ticket) = rx.recv_timeout(IDLE) {
        let close = ticket.request["op"] == "stop";
        let agent =
            ticket.request["surface"] == "browser" || ticket.request["surface"] == "desktop";
        let answer = if guard.closed.load(SeqCst)
            || ticket.serial != guard.serial.load(SeqCst)
            || agent && !guard.fresh()
        {
            Err("changed")
        } else {
            transport.exchange(&ticket.request)
        };
        if close || matches!(answer, Err("closed")) {
            guard.closed.store(true, SeqCst);
            drop(transport);
            let _ = ticket.reply.send(answer);
            return;
        }
        let _ = ticket.reply.send(answer);
    }
    guard.closed.store(true, SeqCst);
}

#[derive(Clone)]
pub(crate) struct Control {
    tx: SyncSender<Ticket>,
    guard: Arc<Guard>,
    serial: u64,
    pub desktop: bool,
    pub name: String,
}
impl Control {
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
        rx.recv_timeout(Duration::from_secs(24))
            .map_err(|_| "closed")?
    }
    pub fn valid(&self) -> bool {
        self.guard.serial.load(SeqCst) == self.serial
            && !self.guard.closed.load(SeqCst)
            && self.guard.fresh()
    }
    pub fn act(&self, a: &Action) -> Result<Value> {
        if !self.valid()
            || !matches!(a.surface.as_str(), "browser" | "desktop")
            || !self.desktop && a.surface == "desktop"
        {
            return Err("changed");
        }
        a.validate()?;
        if matches!(a.op.as_str(), "stop" | "frame")
            || matches!(a.op.as_str(), "terminal" | "files" | "windows")
                && (!self.desktop || a.surface != "desktop")
        {
            return Err("request");
        }
        let result = self.issue(serde_json::to_value(a).map_err(|_| "request")?)?;
        if !self.valid() {
            return Err("changed");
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
}
impl Drop for Session {
    fn drop(&mut self) {
        self.control.guard.revoke();
        self.control.guard.closed.store(true, SeqCst);
        let (reply, _) = mpsc::sync_channel(1);
        let _ = self.control.tx.try_send(Ticket {
            serial: 0,
            request: json!({"op":"stop"}),
            reply,
        });
    }
}
impl Session {
    fn release(&mut self) {
        self.control.guard.revoke();
        self.thread.clear();
        self.control.serial = self.control.guard.serial.load(SeqCst);
        self.key = uuid::Uuid::new_v4().simple().to_string();
    }
    fn status(&self) -> Value {
        json!({"active":true,"session":self.key,"ready":self.ready,"thread":self.thread,
            "desktop":self.control.desktop,"machine":self.control.name})
    }
}
#[derive(Clone, Default)]
pub(crate) struct Hub(Arc<Mutex<BTreeMap<String, Session>>>);
impl Hub {
    pub fn invalidate(&self, id: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.remove(id);
        }
    }
    pub fn for_thread(&self, id: &str, thread: &str, revision: i64) -> Option<Control> {
        let mut map = self.0.lock().ok()?;
        let session = map.get_mut(id)?;
        if !session.control.valid() {
            session.release();
            return None;
        }
        (session.ready && !thread.is_empty() && session.thread == thread && revision == session.rev)
            .then(|| session.control.clone())
    }
    fn start(&self, id: &str, p: &Preferences, cmd: Command) -> Result<Value> {
        let (tx, rx) = mpsc::sync_channel(6);
        let guard = Arc::new(Guard::new());
        let desktop = p.options.screen == Screen::Desktop;
        let control = Control {
            tx,
            guard: guard.clone(),
            serial: 1,
            desktop,
            name: p.options.machine.clone(),
        };
        let entry = Session {
            key: uuid::Uuid::new_v4().simple().to_string(),
            rev: p.revision,
            thread: String::new(),
            control: control.clone(),
            ready: false,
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
        let open = || {
            let worker = Worker::connect(cmd)?;
            std::thread::Builder::new()
                .name("agent-screen".into())
                .spawn(move || run(worker, rx, guard))
                .map_err(|_| "unavailable")?;
            let answer = control.issue(json!(Start {
                id: p.profile_id.clone(),
                desktop
            }))?;
            if answer["desktop"] != desktop
                || answer["width"] != super::WIDTH
                || answer["height"] != super::HEIGHT
            {
                return Err("closed");
            }
            Ok(())
        };
        let outcome = open();
        let mut map = self.0.lock().map_err(|_| "busy")?;
        let s = map.get_mut(id).filter(|s| s.key == key).ok_or("changed")?;
        if let Err(e) = outcome {
            map.remove(id);
            return Err(if e == "closed" && !p.options.machine.is_empty() {
                "remote"
            } else {
                e
            });
        }
        s.ready = true;
        Ok(s.status())
    }
    fn request(&self, db: &EvaDb, id: &str, body: Request) -> Result<Value> {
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
            return self.start(id, p, command(db, p)?);
        }
        let mut map = self.0.lock().map_err(|_| "busy")?;
        if map.get(id).is_some_and(|s| {
            s.control.guard.closed.load(SeqCst) || p.is_none_or(|p| p.revision != s.rev)
        }) {
            map.remove(id);
        }
        let Some(s) = map.get_mut(id) else {
            return if body.op == "status" {
                Ok(json!({"active":false}))
            } else {
                Err("closed")
            };
        };
        if !s.thread.is_empty() && !s.control.guard.fresh() {
            s.release();
        }
        if body.op == "status" {
            return Ok(s.status());
        }
        if s.key != body.session || !s.ready {
            return Err("changed");
        }
        let request = match body.op.as_str() {
            "take" => {
                s.release();
                return Ok(s.status());
            }
            "grant" => {
                let thread = db
                    .get_thread(&body.thread)
                    .ok()
                    .flatten()
                    .filter(|t| t.dot_id == id)
                    .ok_or("thread")?;
                if !s.thread.is_empty() || !s.control.valid() {
                    return Err("changed");
                }
                if thread.project_id.as_deref().is_some_and(|pid| {
                    !crate::projects::get_project(db, pid)
                        .ok()
                        .flatten()
                        .is_some_and(|p| p.shown && !p.sandbox_enabled)
                }) {
                    return Err("sandbox");
                }
                s.release();
                s.thread = thread.id;
                return Ok(s.status());
            }
            "frame" => {
                if let Ok(mut at) = s.control.guard.last_view.lock() {
                    *at = Instant::now();
                }
                if !body.frame_id.is_empty() && !valid_frame_id(&body.frame_id) {
                    return Err("request");
                }
                json!({"op":"frame","frame_id":body.frame_id})
            }
            "input" if s.thread.is_empty() => {
                let action = body.action.ok_or("request")?;
                action.validate()?;
                if !action.surface.is_empty()
                    || matches!(action.op.as_str(), "stop" | "frame" | "observe" | "windows")
                {
                    return Err("request");
                }
                serde_json::to_value(action).map_err(|_| "request")?
            }
            "stop" => {
                s.release();
                s.ready = false;
                json!({"op":"stop"})
            }
            _ => return Err("changed"),
        };
        let control = s.control.clone();
        let original_key = s.key.clone();
        drop(map);
        let mut response = control.issue(request)?;
        let mut map = self.0.lock().map_err(|_| "busy")?;
        let s = map
            .get(id)
            .filter(|s| s.key == original_key)
            .ok_or("changed")?;
        if body.op == "stop" {
            map.remove(id);
            return Ok(json!({"active":false}));
        }
        if body.op == "frame" {
            response["active"] = json!(true);
            response["thread"] = json!(s.thread);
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
    action: Option<Action>,
}

pub(crate) fn explanation(code: &str) -> &'static str {
    match code {
        "changed" => "Control has changed. Check the screen before continuing.",
        "off" => "Turn on a browser or Linux desktop in this agent’s settings.",
        "folder" => "The browser folder must be private and belong to this user.",
        "chrome" => "Install Chrome, Edge or Chromium on the selected computer.",
        "computer" => "Choose a saved SSH connection to Linux or macOS in Machines.",
        "remote" => "Check SSH and install the matching Eva screen helper on the other computer.",
        "display" => {
            "A Linux desktop needs Chromium, Xvfb, xauth, dbus-run-session and Xfwm4 or Openbox."
        }
        "app" => "Install Thunar or Xfce Terminal on the Linux computer.",
        "key" => "This key is unavailable on the virtual keyboard.",
        "thread" => "Open a chat with this agent first.",
        "sandbox" => "Screens are unavailable to agents in sandboxed projects.",
        "busy" => "The screen is busy. Close unused screens and try again.",
        "point" => "Choose a point inside the screen.",
        "tab" => "The tab closed. Choose a visible tab.",
        "url" => "Use an HTTP or HTTPS address without credentials.",
        "page" => "The page could not complete that action. Check the active tab.",
        "request" => "Choose a supported screen action.",
        "closed" => "The screen closed. Start it again to reconnect.",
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
    let result = tokio::task::spawn_blocking(move || {
        let action = body.op.clone();
        let result = st.db.screens.request(&st.db, &id, body);
        if result.is_ok() && matches!(action.as_str(), "start" | "grant" | "take" | "stop") {
            st.db.append_audit(
                "local-owner",
                "agent_screen",
                &format!("agent={id} action={action}"),
            );
        }
        result
    })
    .await
    .unwrap_or(Err("closed"));
    let (status, json) = match result {
        Ok(data) => (StatusCode::OK, data),
        Err(code) => (
            StatusCode::CONFLICT,
            json!({"error":explanation(code),"code":code}),
        ),
    };
    (status, [("Cache-Control", "no-store")], Json(json)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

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
        let control = Control {
            tx,
            guard: Arc::new(Guard::new()),
            serial: 1,
            desktop: false,
            name: String::new(),
        };
        let hub = Hub::default();
        hub.0.lock().unwrap().insert(
            "profile".into(),
            Session {
                key: "old".into(),
                rev: 4,
                thread: "one".into(),
                control: control.clone(),
                ready: true,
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
            entry.release();
            assert!(entry.thread.is_empty());
            assert_ne!(entry.key, "old");
        }
        let count = Count(hits.clone());
        let guard = control.guard.clone();
        let task = std::thread::spawn(move || run(count, rx, guard));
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
        *control.guard.last_view.lock().unwrap() = Instant::now() - WATCH;
        let guard = control.guard.clone();
        let counter = Count(hits.clone());
        let task = std::thread::spawn(move || run(counter, rx, guard));
        assert_eq!(
            stale.recv_timeout(Duration::from_secs(3)).unwrap(),
            Err("changed")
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
}
