//! The agent's browser runs in a separate process, with its own profile.
//! The optional Linux desktop also owns its display. Neither uses the
//! operator's browser, a shared debugging server or a physical screen.
mod browser;
mod controller;
pub(crate) mod ended;
mod events;
mod live;
pub(crate) mod setup;
pub(crate) use controller::{explanation, handle, remote_command, Control, Hub, Lease};
pub(crate) use live::problem_text;
#[cfg(target_os = "linux")]
mod desktop;
mod pipe;
#[cfg(target_os = "macos")]
mod shown;
mod signin;
pub(crate) use signin::{clear_all as clear_windows, keep_window};
pub(crate) mod sites;
pub(crate) use sites::{init as init_sites, seen_at_work, sign_in_host};
#[cfg(test)]
mod walk;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// The port this Eva answers on. An agent's browser must not reach it, or a
/// page could press the owner's own buttons.
static OWN_PORT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
const OWN_PORT_KEY: &str = "EVA_SCREEN_KEEP_OUT";
pub(crate) fn serving(port: u16) {
    let _ = OWN_PORT.set(port);
}
/// The longest text for one field, and the longest choice of a list, in bytes.
pub(crate) const MAX_TEXT: usize = 4096;
pub(crate) const MAX_CHOICE: usize = 400;
/// Eva's port, also in the helper process that starts the browser.
fn kept_out() -> Option<u16> {
    let told = || std::env::var(OWN_PORT_KEY).ok()?.parse().ok();
    OWN_PORT.get().copied().or_else(told)
}

fn can_execute(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

/// What has to be fetched before a browser can start on this computer: on a Mac the small browser
/// of the agents, with a `text` for the card of the one press. Null when nothing is missing.
fn first_needed(home: &Path) -> Result<Value> {
    needed(crate::local::small_browser::state(home), || browser::hidden().is_some())
}

fn needed(mut small: Value, browser: impl Fn() -> bool) -> Result<Value> {
    if small.is_null() || small["installed"] == true {
        return if browser() { Ok(Value::Null) } else { Err("chrome") };
    }
    small["text"] = json!("On a Mac this needs a small browser from Google. It leaves your own Chrome alone.");
    Ok(small)
}

/// The browser of a sign-in window here: whether links that the person clicks elsewhere stay out of
/// it. None when this computer has no browser with a window.
pub(crate) fn shows_sign_ins(home: &Path) -> Option<bool> {
    browser::for_signing_in(home).map(|program| browser::apart(&program))
}

pub(crate) fn prerequisites() -> Value {
    let browser = browser::hidden().is_some();
    let linux = cfg!(target_os = "linux");
    let found = |name: &str| linux && can_execute(&Path::new("/usr/bin").join(name));
    let mut missing = Vec::new();
    if linux {
        for name in ["Xvfb", "xauth", "dbus-run-session"] {
            if !found(name) {
                missing.push(name);
            }
        }
        if !found("xfwm4") && !found("openbox") {
            missing.push("Xfwm4 or Openbox");
        }
    }
    json!({"browser":browser,"desktop":linux&&browser&&missing.is_empty(),
        "missing":missing,"files":found("thunar"),"terminal":found("xfce4-terminal"),
        "distribution":if found("dnf"){"fedora"}else if found("apt-get"){"debian"}else{"other"}})
}

const WIDTH: u16 = 1440;
const HEIGHT: u16 = 900;
// A full RGB frame is 3,888,000 bytes before compression and base64.
const MAX_REPLY: u64 = 6 * 1024 * 1024;
type Result<T> = std::result::Result<T, &'static str>;
/// Takes one line for the daemon. False means nobody reads them any more.
type Sink = Arc<dyn Fn(Value) -> bool + Send + Sync>;

/// Something for the thread that owns the browser.
enum Job {
    Line(Vec<u8>),
    Page(events::Event),
    End,
}

/// Characters a page can use to hide or reorder text.
pub(crate) fn hidden(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        eva_web::lifeline::end(&mut self.0);
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct Action {
    pub op: String,
    pub frame_id: String,
    pub surface: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<u16>,
    pub dy: i16,
    pub right: bool,
    pub double: bool,
    pub held: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub meta: bool,
    pub text: String,
    pub key: String,
    pub tab: String,
    pub url: String,
    /// The number of an item from the last look at the page.
    #[serde(skip_serializing_if = "unset")]
    pub element: u32,
    /// Press Enter after typing.
    #[serde(skip_serializing_if = "unset")]
    pub enter: bool,
    /// Live pictures: whether somebody looks, and at twice the size.
    #[serde(skip_serializing_if = "unset")]
    pub on: bool,
    #[serde(skip_serializing_if = "unset")]
    pub sharp: bool,
    /// The most characters one look may return.
    #[serde(skip_serializing_if = "unset")]
    pub size: u16,
}
fn unset<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}
impl Action {
    fn press(key: &str) -> Self {
        Self {
            op: "key".into(),
            key: key.into(),
            ..Default::default()
        }
    }
    /// One browser step without a pointer or keyboard.
    pub(crate) fn browser(op: &str, url: &str) -> Self {
        Self {
            op: op.into(),
            surface: "browser".into(),
            url: url.into(),
            ..Default::default()
        }
    }
    fn point(&self) -> Result<(u16, u16)> {
        match (self.x, self.y) {
            (Some(x), Some(y)) if x < WIDTH && y < HEIGHT => Ok((x, y)),
            _ => Err("point"),
        }
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if !matches!(self.surface.as_str(), "" | "browser" | "desktop") {
            return Err("request");
        }
        match self.op.as_str() {
            "click" | "move" | "scroll" if self.element > 0 => (),
            "click" | "move" | "up" | "down" | "scroll" => {
                self.point()?;
            }
            // No text empties a field.
            "type"
                if (self.element > 0 || !self.text.is_empty()) && self.text.len() <= MAX_TEXT => (),
            "pick" if self.element > 0 && !self.text.is_empty() && self.text.len() <= MAX_CHOICE => (),
            "key"
                if self.key.chars().count() == 1 && !self.key.contains(char::is_control)
                    || matches!(
                        self.key.as_str(),
                        "Enter"
                            | "Backspace"
                            | "Tab"
                            | "ArrowDown"
                            | "ArrowUp"
                            | "ArrowRight"
                            | "ArrowLeft"
                            | "Delete"
                            | "Escape"
                            | "PageDown"
                            | "PageUp"
                            | "Home"
                            | "End"
                    ) =>
            {
                ()
            }
            "open" => {
                let url = url::Url::parse(&self.url).map_err(|_| "url")?;
                if !matches!(url.scheme(), "http" | "https")
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || !url.has_host()
                    || self.url.len() > 4096
                    || self.url.contains(char::is_control)
                {
                    return Err("url");
                }
            }
            "close" | "tab" if self.tab.len() <= 64 && !self.tab.is_empty() => (),
            "addresses" | "frame" | "observe" | "more" | "changed" | "aim" | "pulse" | "read" | "tabs" | "new"
            | "back" | "past" | "forward" | "reload" | "files" | "terminal" | "windows" | "cast"
            | "accept" | "dismiss" | "stop" => (),
            _ => return Err("request"),
        }
        Ok(())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Start {
    id: String,
    desktop: bool,
    /// Keep cookies between sessions where the browser is otherwise temporary.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    keep: bool,
    /// Pages to open right away, the one in front first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pages: Vec<String>,
}

/// Counts up whenever this Eva and an older helper would misunderstand each other about screens.
/// The setup asks a helper for it, because an Eva that is not published yet has the version
/// number of the last one that was.
pub(super) const LANGUAGE: u32 = 2;

/// Asked instead of a start. A helper from before this question refuses it and ends.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    ask: String,
}

fn private_dir(dir: PathBuf) -> Result<PathBuf> {
    let builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    if let Err(e) = builder.create(&dir) {
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err("folder");
        }
    }
    let meta = dir.symlink_metadata().map_err(|_| "folder")?;
    if !meta.is_dir() || meta.is_symlink() {
        return Err("folder");
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("folder");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no inputs or preconditions.
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err("folder");
        }
    }
    Ok(dir)
}

struct Home {
    profile: PathBuf,
    home: PathBuf,
}
impl Home {
    fn new(base: &Path, id: &str) -> Result<Self> {
        if id.len() != 32
            || !id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            || !base.is_absolute()
        {
            return Err("folder");
        }
        if !base.is_dir() {
            private_dir(base.to_owned())?;
        }
        let root = private_dir(base.join("agent-screens"))?;
        let dir = private_dir(root.join(id))?;
        let profile = private_dir(dir.join("browser"))?;
        let home = private_dir(dir.join("home"))?;
        for entry in ["roaming", "local", "runtime"] {
            private_dir(home.join(entry))?;
        }
        Ok(Self { profile, home })
    }

    fn program(&self, exe: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut cmd = Command::new(exe);
        cmd.env_clear()
            .current_dir(&self.home)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for key in [
            "SystemRoot",
            "WINDIR",
            "COMSPEC",
            "PROGRAMFILES",
            "PROGRAMFILES(X86)",
            "ProgramData",
            "PATH",
            "PATHEXT",
            "TMP",
            "TEMP",
            "TMPDIR",
            "LANG",
            "LC_ALL",
            "TZ",
            "USER",
            "LOGNAME",
            "USERNAME",
            eva_worklevel::STARTED_BY_EVA_ENV,
        ] {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        cmd.env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("roaming"))
            .env("LOCALAPPDATA", self.home.join("local"))
            .env("XDG_RUNTIME_DIR", self.home.join("runtime"));
        #[cfg(unix)]
        cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        cmd
    }
}

// The last frame belongs to one screen-host process and is never persisted.
// A client can omit the picture only when it already holds these exact
// bytes. A new viewer or a missed HTTP reply always gets a complete frame.
#[derive(Default)]
struct FrameCache {
    raw: Vec<u8>,
    id: String,
}
impl FrameCache {
    fn attach(
        &mut self,
        status: &mut Value,
        seen: &str,
        pixels: Vec<u8>,
        encode: impl FnOnce(&[u8]) -> Result<String>,
    ) -> Result<()> {
        if !self.id.is_empty() && self.id == seen && pixels == self.raw {
            status["unchanged"] = json!(true);
        } else {
            status["image"] = Value::String(encode(&pixels)?);
            if self.id.is_empty() || self.raw != pixels {
                self.id = uuid::Uuid::new_v4().simple().to_string();
                self.raw = pixels;
            }
        }
        status["frame_id"] = json!(self.id);
        Ok(())
    }
}
#[cfg(test)]
#[test]
fn unchanged_frame_requires_a_matching_viewer_and_pixels() {
    let mut cache = FrameCache::default();
    let mut status = json!({});
    cache
        .attach(&mut status, "", vec![4], |_| Ok("first".into()))
        .unwrap();
    let id = status["frame_id"].as_str().unwrap().to_owned();
    assert_eq!(status["image"], "first");
    let mut same = json!({});
    cache
        .attach(&mut same, &id, vec![4], |_| {
            panic!("re-encoded the same frame")
        })
        .unwrap();
    assert_eq!(same["unchanged"], true);
    assert!(same.get("image").is_none());
    let mut second_viewer = json!({});
    cache
        .attach(&mut second_viewer, "", vec![4], |_| Ok("first".into()))
        .unwrap();
    assert_eq!(status, second_viewer);
    cache
        .attach(&mut status, &id, vec![8], |_| Ok("second".into()))
        .unwrap();
    assert_ne!(status["frame_id"], id);
    assert_eq!(status["image"], "second");
    cache
        .attach(&mut status, &id, vec![8], |_| Ok("resent".into()))
        .unwrap();
    assert_eq!(status["image"], "resent");
}

struct Host {
    frame: FrameCache,
    browser: browser::Browser,
    #[cfg(target_os = "linux")]
    desktop: Option<desktop::Desktop>,
    // Drop after Chrome has closed. A remote Mac login need not have
    // access to a GUI session, login keychain or a personal browser.
    #[cfg(target_os = "macos")]
    _scratch: Option<tempfile::TempDir>,
}
impl Host {
    fn launch(start: Start, jobs: mpsc::Sender<Job>, sink: Sink) -> Result<Self> {
        #[cfg(target_os = "macos")]
        let scratch = if start.keep {
            None
        } else {
            Some(
                tempfile::Builder::new()
                    .prefix("eva-screen-")
                    .tempdir()
                    .map_err(|_| "folder")?,
            )
        };
        #[cfg(target_os = "macos")]
        let home = match &scratch {
            Some(dir) => Home::new(dir.path(), &start.id)?,
            None => Home::new(&crate::config::default_data_dir(), &start.id)?,
        };
        #[cfg(not(target_os = "macos"))]
        let home = Home::new(&crate::config::default_data_dir(), &start.id)?;
        let command = browser::command(&home, start.desktop)?;
        #[cfg(target_os = "linux")]
        let (command, desktop) = if start.desktop {
            let mut command = command;
            let screen = desktop::Desktop::new(home)?;
            screen.configure(&mut command);
            (command, Some(screen))
        } else {
            (command, None)
        };
        #[cfg(not(target_os = "linux"))]
        if start.desktop {
            return Err("display");
        }
        let temporary = cfg!(target_os = "macos") && !start.keep;
        let mut browser = browser::Browser::new(command, start.desktop, temporary, jobs, sink)?;
        browser.bring_back(&start.pages);
        Ok(Self {
            frame: FrameCache::default(),
            browser,
            #[cfg(target_os = "macos")]
            _scratch: scratch,
            #[cfg(target_os = "linux")]
            desktop,
        })
    }
    fn handle(&mut self, a: Action) -> Result<Value> {
        a.validate()?;
        #[cfg(target_os = "linux")]
        if let Some(d) = &mut self.desktop {
            match a.op.as_str() {
                "frame" => {
                    let mut status = self.browser.info();
                    self.frame
                        .attach(&mut status, &a.frame_id, d.frame()?, desktop::encode)?;
                    status["format"] = json!("png");
                    return Ok(status);
                }
                // Other windows go on when the browser of the desktop is closed.
                "tabs" => return Ok(self.browser.info()),
                "windows" => return d.windows(),
                "terminal" | "files" => return d.launch(&a.op),
                "type" | "key" | "click" | "move" | "down" | "up" | "scroll"
                    if a.surface != "browser" =>
                {
                    return d.input(&a)
                }
                _ => (),
            }
        } else if a.surface == "desktop" {
            return Err("display");
        }
        #[cfg(not(target_os = "linux"))]
        if a.surface == "desktop" {
            return Err("display");
        }
        if a.op == "cast" {
            return self.browser.cast(a.on, a.sharp);
        }
        if a.op != "frame" {
            return self.browser.handle(a);
        }
        let seen = a.frame_id.clone();
        let mut status = self.browser.handle(a)?;
        let Some(Value::String(image)) = status.as_object_mut().and_then(|v| v.remove("image"))
        else {
            return Err("closed");
        };
        self.frame
            .attach(&mut status, &seen, image.into_bytes(), |bytes| {
                std::str::from_utf8(bytes)
                    .map(str::to_owned)
                    .map_err(|_| "closed")
            })?;
        status["format"] = json!("jpeg");
        Ok(status)
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.browser.watch.close();
        let _ = self
            .browser
            .pipe
            .send("Browser.close", json!({}), None, || None);
        let until = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < until && matches!(self.browser.pipe.browser.0.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

pub(super) fn serve() {
    let (jobs, work) = mpsc::channel();
    let lines = jobs.clone();
    let reader = move || {
        let mut stdin = std::io::stdin().lock();
        loop {
            let mut line = Vec::new();
            let read = (&mut stdin)
                .take(64 * 1024)
                .read_until(b'\n', &mut line);
            let whole = read.is_ok() && line.last() == Some(&b'\n');
            let job = if whole { Job::Line(line) } else { Job::End };
            if lines.send(job).is_err() || !whole {
                break;
            }
        }
    };
    if std::thread::Builder::new()
        .name("screen-requests".into())
        .spawn(reader)
        .is_ok()
    {
        // One whole line at a time. Pictures and answers share this pipe.
        let sink = |line: Value| {
            let mut out = std::io::stdout().lock();
            writeln!(out, "{line}").and_then(|_| out.flush()).is_ok()
        };
        serve_jobs(&work, jobs, Arc::new(sink));
    }
}

/// The first request opens the browser. Every later one is a single action.
fn serve_jobs(work: &mpsc::Receiver<Job>, jobs: mpsc::Sender<Job>, sink: Sink) {
    let mut host: Option<Host> = None;
    loop {
        // A page can change its title at any time without a word from Chrome.
        let unsure = host.as_ref().is_some_and(|h| h.browser.unsure());
        let patience = if unsure { Duration::from_secs(1) } else { Duration::MAX };
        let job = match work.recv_timeout(patience) {
            Ok(job) => job,
            Err(mpsc::RecvTimeoutError::Timeout) => Job::Page(events::Event::Loaded),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let line = match job {
            Job::Line(line) => line,
            Job::Page(event) => {
                let lost = host
                    .as_mut()
                    .is_some_and(|h| h.browser.event(event) == Err("closed"));
                if lost {
                    break;
                }
                continue;
            }
            Job::End => break,
        };
        if host.is_none() && serde_json::from_slice::<Ask>(&line).is_ok_and(|a| a.ask == "language") {
            sink(json!({"language": LANGUAGE}));
            break;
        }
        let mut closing = false;
        let result = if let Some(h) = &mut host {
            serde_json::from_slice::<Action>(&line)
                .map_err(|_| "request")
                .and_then(|a| {
                    if a.op == "stop" {
                        closing = true;
                        Ok(json!({}))
                    } else {
                        h.handle(a)
                    }
                })
        } else {
            serde_json::from_slice(&line)
                .map_err(|_| "request")
                .and_then(|start| Host::launch(start, jobs.clone(), sink.clone()))
                .map(|mut h| {
                    let mut info = h.browser.info();
                    // A desktop has its own pictures. They are asked for one by one.
                    info["live"] = json!(info["desktop"] == false);
                    info["language"] = json!(LANGUAGE);
                    host = Some(h);
                    info
                })
        };
        let response = match result {
            Ok(mut info) => {
                info["ok"] = json!(true);
                info
            }
            Err(code) => {
                closing = host.is_none() || code == "closed";
                json!({"ok":false,"error":code})
            }
        };
        if !sink(response) || closing {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn screen_home_cannot_point_to_a_personal_browser() {
        let t = tempfile::tempdir().unwrap();
        for id in ["../default", "", "0000000000000000000000000000000/"] {
            assert!(Home::new(t.path(), id).is_err());
        }
        let a = Home::new(t.path(), &"a".repeat(32)).unwrap();
        let b = Home::new(t.path(), &"b".repeat(32)).unwrap();
        assert_ne!(a.profile, b.profile);
        assert_ne!(a.home, b.home);
        assert_eq!(
            Home::new(t.path(), &"a".repeat(32)).unwrap().profile,
            a.profile
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(
                &a.home,
                t.path().join("agent-screens").join("c".repeat(32)),
            )
            .unwrap();
            assert!(Home::new(t.path(), &"c".repeat(32)).is_err());
        }
    }
    #[test]
    fn screen_actions_are_typed_and_bounded() {
        for url in [
            "file:///etc/hosts",
            "data:,demo",
            "chrome://settings",
            "javascript:history.back()",
            "https://guest@example.org",
        ] {
            assert!(Action {
                op: "open".into(),
                url: url.into(),
                ..Default::default()
            }
            .validate()
            .is_err());
        }
        for op in ["Runtime.evaluate", "start", "grant", "run"] {
            assert!(Action {
                op: op.into(),
                ..Default::default()
            }
            .validate()
            .is_err());
        }
        assert!(serde_json::from_value::<Action>(json!({"op":"open","root":"."})).is_err());
        assert!(Action {
            op: "click".into(),
            x: Some(WIDTH),
            y: Some(0),
            ..Default::default()
        }
        .validate()
        .is_err());
    }
}
