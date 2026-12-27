use super::{
    events::{self, Event, Watch},
    pipe::Pipe,
    Action, Home, Job, Result, Sink, HEIGHT, WIDTH,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// An ordinary browser with a window: for the sign-in window everywhere, and outside a Mac for the
/// work without one too.
pub(super) fn executable() -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(path) = std::env::var_os("EVA_TEST_BROWSER").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    #[cfg(windows)]
    let paths = ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"]
        .into_iter()
        .filter_map(std::env::var_os)
        .flat_map(|base| {
            [
                "Google/Chrome/Application/chrome.exe",
                "Microsoft/Edge/Application/msedge.exe",
            ]
            .map(|file| PathBuf::from(&base).join(file))
        });
    #[cfg(target_os = "macos")]
    let paths = [
        "/Applications/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        "/Applications/Chromium.app/Contents/MacOS/Chromium",
        "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    ]
    .into_iter()
    .map(PathBuf::from);
    #[cfg(not(any(windows, target_os = "macos")))]
    let paths = [
        "/usr/bin/google-chrome-stable",
        "/usr/bin/google-chrome",
        "/usr/bin/chromium",
        "/usr/bin/chromium-browser",
    ]
    .into_iter()
    .map(PathBuf::from);
    paths
        .into_iter()
        .find(|p| p.is_absolute() && super::can_execute(p))
}

/// Google Chrome for Testing is an app of its own for macOS, so no link the person clicks
/// elsewhere opens in it.
pub(super) fn apart(program: &Path) -> bool {
    program.file_name().is_some_and(|name| name == "Google Chrome for Testing")
}

/// The browser for the sign-in window. On a Mac that is Google Chrome for Testing when the person
/// has it or let Eva get it into her data folder `data`.
pub(super) fn for_signing_in(data: &Path) -> Option<PathBuf> {
    let usual = executable();
    if !cfg!(target_os = "macos") || usual.as_deref().is_some_and(apart) {
        return usual;
    }
    eva_plugins::sign_in_browser::program(data).or(usual)
}

/// The browser that works without a window. On a Mac an ordinary one would take the place of its
/// owner's: their click on a link would go there and open nothing.
pub(super) fn hidden() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        crate::local::small_browser::program()
    } else {
        executable()
    }
}

/// The agent's browser never reads or changes the user's login keychain.
/// Kept sign-ins rely on the owner-only profile folder instead. On a Mac the sign-in window and
/// the small browser share that folder, so both keep the data of websites in the older format,
/// the only one that both can read.
fn private_keychain(cmd: &mut Command) {
    #[cfg(target_os = "macos")]
    cmd.args([
        "--use-mock-keychain",
        "--no-pings",
        "--disable-crash-reporter",
        "--disable-features=DomStorageSqlite,DomStorageSqliteNewDatabases,DomStorageSqliteMigration",
    ]);
    #[cfg(not(target_os = "macos"))]
    let _ = cmd;
}

/// Eva ends an agent's browser herself, which Chrome notes as a crash. Without that note its next
/// window doesn't cover the sign-in page with an offer to restore the old pages.
pub(super) fn closed_well(profile: &Path) {
    let file = profile.join("Default").join("Preferences");
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let calm = text.replace(r#""exit_type":"Crashed""#, r#""exit_type":"Normal""#);
    if calm != text {
        let _ = std::fs::write(&file, calm);
    }
}

/// An ordinary browser window with the agent's own profile and no remote
/// control, so its owner can sign in by hand. The first address is in front.
/// When this window is open already, the browser shows them there. `keeper` starts it and ends
/// it again when this Eva is gone.
pub(super) fn window(home: &Home, program: &Path, keeper: Command, addresses: &[&str]) -> Command {
    let mut cmd = keeper;
    cmd.arg(program);
    let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
    profile_arg.push(&home.profile);
    cmd.arg(profile_arg).args([
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-sync",
        "--disable-extensions",
        "--disable-notifications",
        "--disable-background-mode",
        "--disable-session-crashed-bubble",
    ]);
    private_keychain(&mut cmd);
    if addresses.is_empty() {
        cmd.arg("about:blank");
    }
    cmd.args(addresses);
    cmd
}

/// Make Eva's own port unreachable in Chrome. Any name can lead to this
/// computer, so the port decides. Websites share the usual web ports, so
/// there only the names of this computer are closed. The Evas of other computers
/// that are open here stay as closed as this one.
pub(super) fn keep_out(port: u16) -> String {
    let names: &[&str] = if matches!(port, 80 | 443) {
        &["127.0.0.1", "localhost", "*.localhost", "localhost.", "*.localhost.", "[::1]", "[::ffff:7f00:1]", "0.0.0.0", "[::]"]
    } else {
        &["*"]
    };
    let own = names.iter().map(|name| format!("MAP {name}:{port} ^NOTFOUND"));
    let others = crate::open_eva::PORTS.map(|port| format!("MAP *:{port} ^NOTFOUND"));
    format!("--host-resolver-rules={}", own.chain(others).collect::<Vec<_>>().join(","))
}

pub(super) fn command(home: &Home, desktop: bool) -> Result<Command> {
    let mut cmd = home.program(hidden().ok_or("chrome")?);
    let mut profile_arg = std::ffi::OsString::from("--user-data-dir=");
    profile_arg.push(&home.profile);
    cmd.arg(profile_arg)
        .args([
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-sync",
            "--disable-background-networking",
            "--disable-extensions",
            "--disable-notifications",
            "--disable-background-mode",
            "--disable-session-crashed-bubble",
            "--remote-debugging-pipe",
            "--disable-gpu",
        ])
        .arg(format!("--window-size={WIDTH},{HEIGHT}"));
    if desktop {
        cmd.args([
            "--force-device-scale-factor=1",
            "--ozone-platform=x11",
            "--start-maximized",
        ]);
    } else {
        // Drawn at twice the size, so a large view can show sharp text. The
        // page itself still sees an ordinary screen.
        cmd.args(["--force-device-scale-factor=2", "--headless=new"]);
    }
    if let Some(port) = super::kept_out() {
        cmd.arg(keep_out(port));
    }
    private_keychain(&mut cmd);
    cmd.arg("about:blank");
    Ok(cmd)
}

pub(super) struct Browser {
    pub pipe: Pipe,
    pub watch: Arc<Watch>,
    desktop: bool,
    session: String,
    /// The next number for an item of a page. Numbers are never used twice.
    next: u64,
    /// Whether the current step already reached the page.
    acted: bool,
}

/// How many pages of an earlier time open again.
pub(super) const MAX_BACK: usize = 12;

/// The error page writes its code a moment after it begins.
const ERROR_CODE: &str = "(async()=>{for(let i=0;i<20;i++){const c=document.querySelector('.error-code')?.textContent;if(c)return c;await new Promise(d=>setTimeout(d,50))}return ''})()";

fn field(v: &Value, key: &str) -> Result<String> {
    v[key].as_str().map(String::from).ok_or("page")
}

impl Browser {
    pub fn new(
        cmd: Command,
        desktop: bool,
        temporary: bool,
        jobs: mpsc::Sender<Job>,
        sink: Sink,
    ) -> Result<Self> {
        let watch = Watch::new();
        let seen = watch.clone();
        let pipe = Pipe::start(cmd, move |sender| {
            Box::new(move |message| seen.note(message, &sender, &jobs))
        })?;
        let mut b = Self {
            pipe,
            watch,
            desktop,
            session: String::new(),
            next: 1,
            acted: false,
        };
        if temporary {
            let result = b.send(
                "Target.createBrowserContext",
                json!({"disposeOnDetach":true}),
            )?;
            let context = field(&result, "browserContextId")?;
            b.send(
                "Browser.setDownloadBehavior",
                json!({"behavior":"deny","browserContextId":context}),
            )?;
            b.watch.seen().context = Some(context);
        }
        b.send("Target.setDiscoverTargets", json!({"discover":true}))?;
        let blank = b
            .watch
            .seen()
            .tabs()
            .iter()
            .find(|t| t["url"] == "about:blank")
            .and_then(|t| t["targetId"].as_str().map(String::from));
        match blank {
            Some(id) => b.focus(&id)?,
            None => b.new_tab()?,
        }
        #[cfg(test)]
        {
            b.pipe.starting_browser = false;
        }
        // A failed handshake never reaches Host::drop to wake a waiting painter.
        // Start it only once the browser has answered and a page is attached.
        let (painter, sender) = (b.watch.clone(), b.pipe.sender.clone());
        std::thread::Builder::new()
            .name("screen-pictures".into())
            .spawn(move || painter.paint(&sender, &sink))
            .map_err(|_| "chrome")?;
        Ok(b)
    }
    fn send(&mut self, method: &str, params: Value) -> Result<Value> {
        self.pipe.send(method, params, None, || None)
    }
    /// A command for the current page. A question of the page blocks it.
    fn page(&mut self, method: &str, params: Value) -> Result<Value> {
        let watch = &self.watch;
        self.pipe.send(method, params, Some(&self.session), || {
            watch.seen().dialog.is_some().then_some("dialog")
        })
    }

    /// A picture of the current page. While another page comes in, Chrome refuses one or never
    /// answers, and nobody could use the browser until the end of that wait. So ask again.
    fn picture(&mut self) -> Result<Value> {
        let options = json!({"format":"jpeg","quality":76,"captureBeyondViewport":false});
        let (watch, begun, mut seconds) = (&self.watch, Instant::now(), 1);
        loop {
            let asked = Instant::now();
            let answer = self.pipe.send("Page.captureScreenshot", options.clone(), Some(&self.session), || {
                if watch.seen().dialog.is_some() {
                    return Some("dialog");
                }
                (asked.elapsed() > Duration::from_secs(seconds)).then_some("slow")
            });
            match answer {
                Err("page") if begun.elapsed() < Duration::from_secs(2) => std::thread::sleep(Duration::from_millis(50)),
                Err("slow") if seconds < 7 => seconds += 3,
                answer => return answer,
            }
        }
    }

    fn focus(&mut self, id: &str) -> Result<()> {
        if !self.session.is_empty() {
            let _ = self.send(
                "Target.detachFromTarget",
                json!({"sessionId":self.session}),
            );
        }
        let attached = self
            .send(
                "Target.attachToTarget",
                json!({"targetId":id,"flatten":true}),
            )
            .map_err(|_| "tab")?;
        self.session = field(&attached, "sessionId")?;
        self.watch.set(|seen| seen.switch(id, &self.session, id));
        self.page("Page.enable", json!({}))?;
        if !self.desktop {
            self.page(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":WIDTH,"height":HEIGHT,"deviceScaleFactor":1,"mobile":false}),
            )?;
        }
        self.send("Target.activateTarget", json!({"targetId":id}))?;
        self.screencast()
    }
    /// Send live pictures of the current tab while somebody is looking.
    fn screencast(&mut self) -> Result<()> {
        let Some(sharp) = self.watch.seen().cast() else {
            return Ok(());
        };
        self.page("Page.startScreencast", events::screencast(sharp))?;
        Ok(())
    }
    pub fn cast(&mut self, on: bool, sharp: bool) -> Result<Value> {
        let before = self.watch.seen().cast();
        self.watch.set(|seen| seen.set_cast(on.then_some(sharp)));
        if before.is_some() {
            let _ = self.page("Page.stopScreencast", json!({}));
        }
        match self.screencast() {
            // The pictures begin when the page's question is answered.
            Ok(()) | Err("dialog") => Ok(json!({})),
            Err(e) => Err(e),
        }
    }
    fn new_tab(&mut self) -> Result<()> {
        let mut options = json!({"url":"about:blank"});
        if let Some(id) = &self.watch.seen().context {
            options["browserContextId"] = json!(id);
        }
        let id = field(&self.send("Target.createTarget", options)?, "targetId")?;
        self.focus(&id)
    }
    /// Open pages from an earlier time. They load while the first answer is already on its way.
    pub fn bring_back(&mut self, pages: &[String]) {
        let mut pages = pages.iter().filter(|url| Action::browser("open", url).validate().is_ok()).take(MAX_BACK);
        if let Some(front) = pages.next() {
            let _ = self.navigate("Page.navigate", json!({"url":front}));
        }
        let context = self.watch.seen().context.clone();
        for url in pages {
            let mut options = json!({"url":url,"background":true});
            if let Some(id) = &context {
                options["browserContextId"] = json!(id);
            }
            let _ = self.send("Target.createTarget", options);
            // Read after each one, so that they stay in this order.
            let _ = self.refresh();
        }
    }
    /// Read the current titles and addresses of all tabs.
    fn refresh(&mut self) -> Result<()> {
        self.watch.seen().painted = false;
        let mut found = self.send("Target.getTargets", json!({}))?;
        let targets = found["targetInfos"].as_array_mut().ok_or("page")?;
        let targets = std::mem::take(targets);
        self.watch.update(|seen| seen.set_targets(targets));
        Ok(())
    }
    /// Whether the page changed since its title was read.
    pub fn unsure(&self) -> bool {
        self.watch.seen().painted
    }
    /// What Chrome reported on its own since the last request.
    pub fn event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::Loaded => self.refresh()?,
            // `unsure` is true now, and the titles are read once it is quiet.
            Event::Painted => (),
            Event::Opened(id) => {
                let usable = self
                    .watch
                    .seen()
                    .tabs()
                    .iter()
                    .any(|t| t["targetId"] == id.as_str());
                if usable {
                    self.focus(&id)?;
                }
            }
            Event::Gone => {
                let other = {
                    let seen = self.watch.seen();
                    let left = seen.tabs();
                    left.last()
                        .and_then(|t| t["targetId"].as_str().map(String::from))
                };
                self.session.clear();
                match other {
                    Some(id) => self.focus(&id)?,
                    None => self.new_tab()?,
                }
            }
            // A link led nowhere. Only Chrome's own error page says why.
            Event::Failed => {
                let shown = self.page(
                    "Runtime.evaluate",
                    json!({"expression":ERROR_CODE,"returnByValue":true,"awaitPromise":true}),
                )?;
                let code = events::reason(shown["result"]["value"].as_str().unwrap_or(""));
                self.watch.set(|seen| {
                    if let Some((reason, _)) = seen.problem.as_mut().filter(|(code, _)| code.is_empty()) {
                        *reason = code.into();
                    }
                });
            }
        }
        Ok(())
    }
    pub fn info(&mut self) -> Value {
        let _ = self.refresh();
        let mut out = self.watch.seen().info();
        out["desktop"] = json!(self.desktop);
        out["width"] = json!(WIDTH);
        out["height"] = json!(HEIGHT);
        out
    }

    /// Run the fixed page script in its own world of the current page.
    fn ask(&mut self, op: &str, mut args: Value) -> Result<Value> {
        let frame = self.watch.seen().frame.clone();
        let world = self.page(
            "Page.createIsolatedWorld",
            json!({"frameId":frame,"worldName":"eva-read"}),
        )?;
        args["next"] = json!(self.next);
        let call = format!(
            "({})({},{args})",
            include_str!("page.js").trim_end(),
            json!(op)
        );
        let mut result = self.page(
            "Runtime.evaluate",
            json!({"contextId":world["executionContextId"],"expression":call,
                "returnByValue":true,"awaitPromise":true}),
        )?;
        let mut value = result["result"]["value"].take();
        let fields = value.as_object_mut().ok_or("page")?;
        if let Some(next) = fields.remove("next").and_then(|n| n.as_u64()) {
            self.next = next;
        }
        Ok(value)
    }
    /// Look at the page. The answer names the tab it came from.
    fn look(&mut self, op: &str, args: Value) -> Result<Value> {
        let mut view = self.ask(op, args)?;
        self.refresh()?;
        view["page"] = self.watch.seen().page();
        view["width"] = json!(WIDTH);
        view["height"] = json!(HEIGHT);
        Ok(view)
    }
    fn key(&mut self, a: &Action) -> Result<()> {
        let k = &a.key;
        let code = match k.as_str() {
            "Enter" => 13,
            "Tab" => 9,
            "Backspace" => 8,
            "ArrowLeft" => 37,
            "ArrowRight" => 39,
            "ArrowUp" => 38,
            "ArrowDown" => 40,
            "Escape" => 27,
            "Delete" => 46,
            "Home" => 36,
            "End" => 35,
            "PageUp" => 33,
            "PageDown" => 34,
            _ => k.to_uppercase().chars().next().ok_or("request")? as u32,
        };
        let mods =
            u8::from(a.alt) + 2 * u8::from(a.ctrl) + 4 * u8::from(a.meta) + 8 * u8::from(a.shift);
        let mut event =
            json!({"type":"rawKeyDown","key":k,"windowsVirtualKeyCode":code,"modifiers":mods});
        if k == "Enter" || k.chars().count() == 1 && !a.ctrl && !a.alt && !a.meta {
            event["type"] = json!("keyDown");
            event["text"] = json!(if k == "Enter" { "\r" } else { k.as_str() });
        }
        self.acted = true;
        self.page("Input.dispatchKeyEvent", event)?;
        self.page(
            "Input.dispatchKeyEvent",
            json!({"type":"keyUp","key":k,"windowsVirtualKeyCode":code,"modifiers":mods}),
        )?;
        Ok(())
    }
    fn pointer(&mut self, a: &Action) -> Result<()> {
        let (x, y) = a.point()?;
        let op = "Input.dispatchMouseEvent";
        self.acted = true;
        match a.op.as_str() {
            "move" => {
                self.page(
                    op,
                    json!({"type":"mouseMoved","x":x,"y":y,"buttons":u8::from(a.held)}),
                )?;
            }
            "scroll" => {
                self.page(
                    op,
                    json!({"type":"mouseWheel","x":x,"y":y,"deltaX":0,"deltaY":a.dy}),
                )?;
            }
            // The desktop UI already sent the first click. A single tool
            // request for a double click needs both pairs of events.
            _ => {
                if a.op == "click" {
                    self.page(op, json!({"type":"mouseMoved","x":x,"y":y}))?;
                }
                for count in (if a.double && a.surface.is_empty() {
                    2
                } else {
                    1
                })..=if a.double { 2 } else { 1 }
                {
                    let mut event = json!({"x":x,"y":y,"button":if a.right{"right"}else{"left"},"clickCount":count});
                    if a.op != "up" {
                        event["type"] = json!("mousePressed");
                        self.page(op, event.clone())?;
                    }
                    if a.op != "down" {
                        event["type"] = json!("mouseReleased");
                        self.page(op, event)?;
                    }
                }
            }
        }
        Ok(())
    }
    /// Find the item an action is meant for, and where a click reaches it.
    fn aim(&mut self, a: &Action) -> Result<Value> {
        let args = match (a.element, a.x, a.y) {
            (0, Some(x), Some(y)) => json!({"x":x,"y":y}),
            (0, ..) => json!({"focused":true}),
            (n, ..) => json!({"element":n}),
        };
        let mut target = self.ask("aim", args)?;
        target["page"] = self.watch.seen().page();
        Ok(target)
    }
    /// Move to an item and make sure it is still the one in front. Returns
    /// the action at that point, or what is wrong.
    fn reach(&mut self, a: &Action) -> Result<std::result::Result<Action, Value>> {
        let mut at = a.clone();
        if a.element == 0 {
            return Ok(Ok(at));
        }
        if at.x.is_none() || at.y.is_none() {
            let target = self.aim(a)?;
            if target.get("problem").is_some() {
                return Ok(Err(target));
            }
            let place = |key: &str| target[key].as_u64().and_then(|n| u16::try_from(n).ok());
            (at.x, at.y) = (place("x"), place("y"));
        }
        let check = self.ask("check", json!({"element":a.element,"x":at.x,"y":at.y}))?;
        Ok(if check.get("problem").is_some() {
            Err(check)
        } else {
            Ok(at)
        })
    }
    fn type_text(&mut self, a: &Action) -> Result<Value> {
        if a.element > 0 {
            let result = self.ask("focus", json!({"element":a.element,"text":a.text}))?;
            if result.get("problem").is_some() {
                return Ok(result);
            }
            self.acted = result["done"] == true;
        }
        if self.acted {
            // The field took the whole value at once.
        } else if a.text.is_empty() {
            self.key(&Action::press("Delete"))?;
        } else {
            self.acted = true;
            self.page("Input.insertText", json!({"text":a.text}))?;
        }
        if a.enter {
            self.key(&Action::press("Enter"))?;
        }
        Ok(json!({}))
    }
    /// Ask for an address without waiting for it. The events tell when its
    /// page begins, so a slow site never blocks the screen.
    fn navigate(&mut self, method: &str, params: Value) -> Result<()> {
        if self.watch.seen().dialog.is_some() {
            return Err("dialog");
        }
        let url = params["url"].as_str().unwrap_or("").to_owned();
        // Keep the state locked, so the answer cannot arrive first.
        let mut seen = self.watch.seen();
        let id = self
            .pipe
            .sender
            .post(method, params, Some(&self.session))?;
        let known = method == "Page.navigate";
        seen.asked_for(if known { id } else { 0 }, &url);
        drop(seen);
        self.watch.update(|_| ());
        Ok(())
    }
    pub fn handle(&mut self, a: Action) -> Result<Value> {
        self.acted = false;
        // An open question blocks the page, so a step would wait behind it.
        let step = matches!(a.op.as_str(), "click" | "up" | "down" | "key" | "type" | "pick");
        if step && self.watch.seen().dialog.is_some() {
            return Err("dialog");
        }
        match self.act(&a) {
            // The step itself was done. The page asks something before it goes on.
            Err("dialog") if step && self.acted => Ok(json!({})),
            answer => answer,
        }
    }
    fn act(&mut self, a: &Action) -> Result<Value> {
        // A notice belongs to the step that caused it.
        if matches!(a.op.as_str(), "click" | "key" | "type" | "pick") {
            self.watch.update(|seen| seen.said.clear());
        }
        let budget = json!({"budget":if a.size == 0 { 4000 } else { a.size }});
        match a.op.as_str() {
            // Whoever looks asks this every few seconds, so a browser that died does not stay a still picture.
            "tabs" if !self.pipe.open() => return Err("closed"),
            "tabs" => return Ok(self.info()),
            "addresses" => {
                self.refresh()?;
                return Ok(json!({"addresses":self.watch.seen().addresses()}));
            }
            "observe" => return self.look("look", budget),
            "more" | "changed" => return self.look(&a.op, budget),
            "read" => return self.look("read", json!({})),
            "aim" => return self.aim(a),
            "pulse" => {
                let (waiting, document) = {
                    let seen = self.watch.seen();
                    (seen.opening || seen.dialog.is_some(), seen.document.clone())
                };
                let mut state = if waiting {
                    json!({})
                } else {
                    self.ask("pulse", json!({"text":a.text})).unwrap_or(json!({}))
                };
                self.refresh()?;
                let seen = self.watch.seen();
                let info = seen.info();
                for key in ["loading", "problem", "dialog", "said"] {
                    state[key] = info[key].clone();
                }
                state["opening"] = json!(seen.opening);
                state["document"] = json!(document);
                state["page"] = seen.page();
                return Ok(state);
            }
            "frame" => {
                let mut picture = self.picture()?;
                let mut status = self.info();
                status["image"] = picture["data"].take();
                return Ok(status);
            }
            "tab" | "close" => {
                let (known, current, other) = {
                    let seen = self.watch.seen();
                    let tabs = seen.tabs();
                    let id = |t: &&Value| t["targetId"].as_str().map(String::from);
                    (
                        tabs.iter().any(|t| t["targetId"] == a.tab.as_str()),
                        seen.target == a.tab,
                        tabs.iter().find(|t| t["targetId"] != a.tab.as_str()).and_then(id),
                    )
                };
                if !known {
                    return Err("tab");
                }
                if a.op == "tab" {
                    self.focus(&a.tab)?;
                } else {
                    if current {
                        match other {
                            Some(id) => self.focus(&id)?,
                            None => self.new_tab()?,
                        }
                    }
                    self.send("Target.closeTarget", json!({"targetId":a.tab}))?;
                }
            }
            "new" => self.new_tab()?,
            "reload" => self.navigate("Page.reload", json!({}))?,
            "open" => self.navigate("Page.navigate", json!({"url":a.url}))?,
            "back" | "forward" => {
                let h = self.page("Page.getNavigationHistory", json!({}))?;
                let index = h["currentIndex"].as_i64().ok_or("page")?
                    + if a.op == "forward" { 1 } else { -1 };
                let Some(id) = h["entries"][index as usize]["id"].as_i64() else {
                    return Ok(json!({"problem":"no page"}));
                };
                self.navigate("Page.navigateToHistoryEntry", json!({"entryId":id}))?;
            }
            // Where "back" would lead.
            "past" => {
                let h = self.page("Page.getNavigationHistory", json!({}))?;
                let last = h["currentIndex"].as_u64().and_then(|now| now.checked_sub(1));
                let address = last.map(|at| h["entries"][at as usize]["url"].clone());
                return Ok(address.map_or(json!({"problem":"no page"}), |url| json!({"href":url})));
            }
            "accept" | "dismiss" => {
                self.send_dialog(a)?;
            }
            "type" => return self.type_text(a),
            "key" => {
                if a.element > 0 {
                    let result = self.ask("focus", json!({"element":a.element}))?;
                    if result.get("problem").is_some() {
                        return Ok(result);
                    }
                }
                self.key(a)?;
            }
            "pick" => {
                self.acted = true;
                return self.ask("pick", json!({"element":a.element,"text":a.text}));
            }
            "click" | "move" | "down" | "up" | "scroll" => match self.reach(a)? {
                Ok(at) => self.pointer(&at)?,
                Err(problem) => return Ok(problem),
            },
            "terminal" | "files" => return Err("display"),
            _ => return Err("request"),
        }
        Ok(json!({}))
    }
    fn send_dialog(&mut self, a: &Action) -> Result<()> {
        if self.watch.seen().dialog.is_none() {
            return Err("no question");
        }
        self.pipe.send(
            "Page.handleJavaScriptDialog",
            json!({"accept":a.op == "accept","promptText":a.text}),
            Some(&self.session),
            || None,
        )?;
        self.watch.set(|seen| seen.dialog = None);
        Ok(())
    }
}

#[test]
fn a_browser_that_exits_before_attaching_a_page_releases_the_viewer() {
    // This program exits without answering a single browser command.
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--list", "--exact", "no_such_test"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let (jobs, _events) = mpsc::channel();
    let (send, viewer) = mpsc::channel();
    let sink = Arc::new(move |line| send.send(line).is_ok());
    assert!(matches!(Browser::new(cmd, false, false, jobs, sink), Err("closed")));
    assert_eq!(
        viewer.recv_timeout(Duration::from_secs(2)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
}
