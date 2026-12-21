use super::{pipe::Pipe, Action, Home, Result, HEIGHT, WIDTH};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::Command;

pub(super) fn executable() -> Option<PathBuf> {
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

pub(super) fn command(home: &Home, desktop: bool) -> Result<Command> {
    let mut cmd = home.program(executable().ok_or("chrome")?);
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
            "--force-device-scale-factor=1",
        ])
        .arg(format!("--window-size={WIDTH},{HEIGHT}"));
    if desktop {
        cmd.args(["--ozone-platform=x11", "--start-maximized"]);
    } else {
        cmd.arg("--headless=new");
    }
    // Only used with the disposable macOS profile and an off-the-record
    // context. Never read or modify the user's login keychain.
    #[cfg(target_os = "macos")]
    cmd.args([
        "--use-mock-keychain",
        "--no-pings",
        "--disable-crash-reporter",
    ]);
    cmd.arg("about:blank");
    Ok(cmd)
}

pub(super) struct Browser {
    pub pipe: Pipe,
    desktop: bool,
    target: String,
    session: String,
    context: Option<String>,
}

fn field(v: &Value, key: &str) -> Result<String> {
    v[key].as_str().map(String::from).ok_or("page")
}

impl Browser {
    pub fn new(cmd: Command, desktop: bool) -> Result<Self> {
        let mut b = Self {
            pipe: Pipe::start(cmd)?,
            desktop,
            target: String::new(),
            session: String::new(),
            context: None,
        };
        if cfg!(target_os = "macos") {
            let result = b.send(
                "Target.createBrowserContext",
                json!({"disposeOnDetach":true}),
            )?;
            let context = field(&result, "browserContextId")?;
            b.send(
                "Browser.setDownloadBehavior",
                json!({"behavior":"deny","browserContextId":context}),
            )?;
            b.context = Some(context);
        }
        match b.list()?.iter().find(|t| t["url"] == "about:blank") {
            Some(t) => b.focus(&field(t, "targetId")?)?,
            None => b.new_tab()?,
        }
        Ok(b)
    }
    fn send(&mut self, method: &str, params: Value) -> Result<Value> {
        self.pipe.send(method, params, None)
    }
    fn page(&mut self, method: &str, params: Value) -> Result<Value> {
        self.pipe.send(method, params, Some(&self.session))
    }
    fn list(&mut self) -> Result<Vec<Value>> {
        let mut targets = self.send("Target.getTargets", json!({}))?;
        let rows = targets["targetInfos"].as_array_mut().ok_or("page")?;
        Ok(rows
            .drain(..)
            .filter(|t| {
                self.context
                    .as_ref()
                    .is_none_or(|id| t["browserContextId"] == *id)
                    && t["type"] == "page"
                    && t["url"].as_str().is_some_and(|url| {
                        url == "about:blank"
                            || url.starts_with("https://")
                            || url.starts_with("http://")
                    })
            })
            .collect())
    }

    fn focus(&mut self, id: &str) -> Result<()> {
        if !self.list()?.iter().any(|t| t["targetId"] == id) {
            return Err("tab");
        }
        if !self.session.is_empty() {
            let _ = self.send("Target.detachFromTarget", json!({"sessionId":self.session}));
        }
        self.session = field(
            &self.send(
                "Target.attachToTarget",
                json!({"targetId":id,"flatten":true}),
            )?,
            "sessionId",
        )?;
        self.target = id.to_string();
        self.page("Page.enable", json!({}))?;
        if !self.desktop {
            self.page(
                "Emulation.setDeviceMetricsOverride",
                json!({"width":WIDTH,"height":HEIGHT,"deviceScaleFactor":1,"mobile":false}),
            )?;
        }
        self.send("Target.activateTarget", json!({"targetId":id}))?;
        Ok(())
    }
    fn new_tab(&mut self) -> Result<()> {
        let mut options = json!({"url":"about:blank"});
        if let Some(id) = &self.context {
            options["browserContextId"] = json!(id);
        }
        let id = field(&self.send("Target.createTarget", options)?, "targetId")?;
        self.focus(&id)
    }
    fn label(&self, t: &Value) -> Value {
        let title = t["title"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(128)
            .collect::<String>();
        let url = t["url"].as_str().unwrap_or("");
        let origin = url::Url::parse(url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        json!({"title":title,"site":origin,"id":t["targetId"],"active":t["targetId"]==self.target})
    }
    pub fn info(&mut self) -> Result<Value> {
        let list = self.list()?;
        if !list.iter().any(|t| t["targetId"] == self.target) {
            if let Some(t) = list.first() {
                self.focus(&field(t, "targetId")?)?;
            }
        }
        let tabs: Vec<_> = list.iter().take(32).map(|t| self.label(t)).collect();
        Ok(
            json!({"desktop":self.desktop,"temporary":self.context.is_some(),"width":WIDTH,"height":HEIGHT,"tabs":tabs}),
        )
    }
    fn observe(&mut self) -> Result<Value> {
        let tab = self
            .list()?
            .into_iter()
            .find(|t| t["targetId"] == self.target)
            .ok_or("tab")?;
        let frame = self.page("Page.getFrameTree", json!({}))?;
        let context = self.page(
            "Page.createIsolatedWorld",
            json!({"frameId":frame["frameTree"]["frame"]["id"],"worldName":"eva-read"}),
        )?;
        let mut result = self.page(
            "Runtime.evaluate",
            json!({"contextId":context["executionContextId"],
            "expression":include_str!("read-page.js"),"returnByValue":true}),
        )?;
        let mut page = result["result"]["value"].take();
        if !page.is_object() {
            return Err("page");
        }
        page["page"] = self.label(&tab);
        Ok(page)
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
    pub fn handle(&mut self, a: Action) -> Result<Value> {
        match a.op.as_str() {
            "tabs" => return self.info(),
            "observe" => return self.observe(),
            "frame" => {
                let mut status = self.info()?;
                let mut frame = self.page(
                    "Page.captureScreenshot",
                    json!({"format":"jpeg","quality":76,"captureBeyondViewport":false}),
                )?;
                status["image"] = frame["data"].take();
                return Ok(status);
            }
            "tab" => self.focus(&a.tab)?,
            "new" => self.new_tab()?,
            "close" => {
                let list = self.list()?;
                if !list.iter().any(|t| t["targetId"] == a.tab) {
                    return Err("tab");
                }
                if self.target == a.tab {
                    if let Some(other) = list.iter().find(|t| t["targetId"] != a.tab) {
                        self.focus(&field(other, "targetId")?)?;
                    } else {
                        self.new_tab()?;
                    }
                }
                self.send("Target.closeTarget", json!({"targetId":a.tab}))?;
            }
            "reload" => {
                self.page("Page.reload", json!({}))?;
            }
            "open" => {
                self.send("Target.activateTarget", json!({"targetId":self.target}))?;
                let response = self.page("Page.navigate", json!({"url":a.url}))?;
                if response.get("errorText").is_some() {
                    return Err("page");
                }
            }
            "back" | "forward" => {
                let h = self.page("Page.getNavigationHistory", json!({}))?;
                let index = h["currentIndex"].as_i64().ok_or("page")?
                    + if a.op == "forward" { 1 } else { -1 };
                if let Some(id) = h["entries"][index as usize]["id"].as_i64() {
                    self.page("Page.navigateToHistoryEntry", json!({"entryId":id}))?;
                }
            }
            "type" => {
                self.page("Input.insertText", json!({"text":a.text}))?;
            }
            "key" => self.key(&a)?,
            "click" | "move" | "down" | "up" | "scroll" => self.pointer(&a)?,
            "terminal" | "files" => return Err("display"),
            _ => return Err("request"),
        }
        Ok(json!({}))
    }
}
