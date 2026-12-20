//! Shared headless-browser process guard, test budget, and minimal loopback CDP client.
#![forbid(unsafe_code)]

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

pub const HEADLESS_TEST_TIMEOUT: Duration = Duration::from_secs(120);
pub const DEFAULT_MAX_CONCURRENT_BROWSERS: usize = 2;
pub const DEFAULT_STATE_WAIT_TIMEOUT: Duration = Duration::from_secs(45);
pub const DEFAULT_SERVER_READY_TIMEOUT: Duration = Duration::from_secs(10);
const BROWSER_CANDIDATES: &[&str] = &[
    "/usr/bin/chromium-browser",
    "/usr/bin/chromium",
    "/usr/bin/google-chrome",
];

static NEXT_PROFILE_SEQ: AtomicU64 = AtomicU64::new(0);
static GLOBAL_BROWSER_LIMITER: LazyLock<BrowserLimiter> =
    LazyLock::new(|| BrowserLimiter::new(DEFAULT_MAX_CONCURRENT_BROWSERS));

/// Process-wide concurrency limiter for headless browsers.
pub struct BrowserLimiter {
    max: usize,
    active: Mutex<usize>,
    cond: Condvar,
}

/// RAII permit returned by [`BrowserLimiter::acquire`].
pub struct BrowserPermit<'a> {
    limiter: &'a BrowserLimiter,
}

impl BrowserLimiter {
    pub fn new(max: usize) -> Self {
        assert!(max > 0, "BrowserLimiter max must be at least 1");
        Self {
            max,
            active: Mutex::new(0),
            cond: Condvar::new(),
        }
    }

    pub fn max(&self) -> usize {
        self.max
    }

    pub fn active(&self) -> usize {
        *self.active.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn acquire(&self) -> BrowserPermit<'_> {
        let mut guard = self.active.lock().unwrap_or_else(|e| e.into_inner());
        while *guard >= self.max {
            guard = self.cond.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
        *guard += 1;
        BrowserPermit { limiter: self }
    }

    fn test_slot(&self) -> (BrowserPermit<'_>, Instant) {
        let permit = self.acquire();
        (permit, Instant::now() + HEADLESS_TEST_TIMEOUT)
    }
}

impl Drop for BrowserPermit<'_> {
    fn drop(&mut self) {
        let mut guard = self
            .limiter
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = guard.saturating_sub(1);
        self.limiter.cond.notify_one();
    }
}

/// Shared process-wide limiter capping how many headless browsers run at once.
pub fn global_browser_limiter() -> &'static BrowserLimiter {
    &GLOBAL_BROWSER_LIMITER
}

/// Poll a loopback HTTP stand-in server once for readiness before starting a browser.
pub fn wait_for_http_ready(
    addr: SocketAddr,
    path: &str,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    let mut last_err = String::from("no response yet");
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "stand-in server at http://{addr}{path} not ready within {:.1}s: {last_err}",
                timeout.as_secs_f32()
            ));
        }
        let remaining = deadline.saturating_duration_since(now);
        let connect_timeout = remaining.min(Duration::from_secs(1));
        match TcpStream::connect_timeout(&addr, connect_timeout) {
            Ok(mut stream) => {
                let io_timeout = remaining.min(Duration::from_secs(2));
                let _ = stream.set_read_timeout(Some(io_timeout));
                let _ = stream.set_write_timeout(Some(io_timeout));
                let req = format!(
                    "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                    addr.port()
                );
                if let Err(err) = stream.write_all(req.as_bytes()).and_then(|_| stream.flush()) {
                    last_err = format!("write failed: {err}");
                } else {
                    let mut reader = BufReader::new(stream);
                    let mut status_line = String::new();
                    match reader.read_line(&mut status_line) {
                        Ok(n) if n > 0 && status_line.starts_with("HTTP/") => {
                            let mut drain = Vec::new();
                            let _ = reader.read_to_end(&mut drain);
                            return Ok(());
                        }
                        Ok(_) => last_err = format!("unexpected status line: {status_line:?}"),
                        Err(err) => last_err = format!("read failed: {err}"),
                    }
                }
            }
            Err(err) => last_err = format!("connect failed: {err}"),
        }
        thread::sleep(Duration::from_millis(20));
    }
}

/// Locate an installed Chromium/Chrome binary on this machine.
///
/// `EVA_TEST_BROWSER` names one to use first: the full path of a Chromium or Chrome program.
/// That is how these checks run on a computer where the browser is not at one of the usual
/// Linux paths (macOS, Windows). The browser is started headless with its own scratch profile.
pub fn find_headless_browser() -> Option<&'static str> {
    static FROM_ENV: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let from_env = FROM_ENV.get_or_init(|| {
        std::env::var("EVA_TEST_BROWSER")
            .ok()
            .filter(|p| !p.trim().is_empty() && Path::new(p).exists())
    });
    if let Some(path) = from_env {
        return Some(path.as_str());
    }
    BROWSER_CANDIDATES
        .iter()
        .copied()
        .find(|p| Path::new(p).exists())
}

/// Allocate a unique temporary profile directory path for a headless-browser run.
pub fn unique_browser_profile_dir(prefix: &str) -> PathBuf {
    let seq = NEXT_PROFILE_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "eva-web-cdp-{prefix}-{}-{seq}",
        std::process::id()
    ))
}

#[cfg(target_os = "linux")]
fn collect_descendant_pids(root_pid: u32) -> Vec<u32> {
    let mut children_by_ppid: std::collections::HashMap<u32, Vec<u32>> =
        std::collections::HashMap::new();
    if let Ok(entries) = std::fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let Some(rparen) = stat.rfind(')') else {
                continue;
            };
            let mut fields = stat[rparen + 1..].split_whitespace();
            let _state = fields.next();
            if let Some(ppid_str) = fields.next() {
                if let Ok(ppid) = ppid_str.parse::<u32>() {
                    children_by_ppid.entry(ppid).or_default().push(pid);
                }
            }
        }
    }
    let mut out = Vec::new();
    let mut stack = vec![root_pid];
    while let Some(pid) = stack.pop() {
        if let Some(kids) = children_by_ppid.get(&pid) {
            for &kid in kids {
                out.push(kid);
                stack.push(kid);
            }
        }
    }
    out
}

fn kill_process_tree(root_pid: u32, child: &mut Option<Child>) {
    #[cfg(target_os = "linux")]
    {
        let descendants = collect_descendant_pids(root_pid);
        if !descendants.is_empty() {
            let mut cmd = Command::new("kill");
            cmd.arg("-9")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            for pid in descendants.iter().rev() {
                cmd.arg(pid.to_string());
            }
            let _ = cmd.status();
        }
        if let Some(c) = child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        } else {
            let _ = Command::new("kill")
                .args(["-9", &root_pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        // Sweep any child forked right before root exited.
        let stragglers = collect_descendant_pids(root_pid);
        if !stragglers.is_empty() {
            let mut cmd = Command::new("kill");
            cmd.arg("-9")
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            for pid in stragglers.iter().rev() {
                cmd.arg(pid.to_string());
            }
            let _ = cmd.status();
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let _ = Command::new("pkill")
            .args(["-KILL", "-P", &root_pid.to_string()])
            .status();
        if let Some(c) = child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &root_pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if let Some(c) = child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    *child = None;
}

// A disposable user data directory alone still lets Chrome ask macOS for
// persistent keychain storage. These switches are for disposable profiles
// only, never for a browser opened by the user.
fn scratch_browser_args(mac: bool) -> &'static [&'static str] {
    const ARGS: &[&str] = &[
        "--use-mock-keychain",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-extensions",
        "--disable-sync",
    ];
    if mac { ARGS } else { &ARGS[1..] }
}

/// Guard that owns a headless-browser (or stand-in) process and its temporary profile folder.
/// On drop — whether the caller succeeds, fails, times out, or panics — it terminates the process
/// and all of its descendants by PID and removes the profile folder.
pub struct HeadlessBrowserGuard {
    child: Option<Child>,
    pid: u32,
    profile_dir: PathBuf,
    _permit: BrowserPermit<'static>,
}

impl HeadlessBrowserGuard {
    pub fn spawn(program: &str, args: &[&str], profile_dir: PathBuf) -> io::Result<Self> {
        Self::spawn_with_permit(program, args, profile_dir, global_browser_limiter().acquire())
    }

    fn spawn_with_permit(
        program: &str,
        args: &[&str],
        profile_dir: PathBuf,
        permit: BrowserPermit<'static>,
    ) -> io::Result<Self> {
        std::fs::create_dir_all(&profile_dir)?;
        let child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let pid = child.id();
        Ok(Self {
            child: Some(child),
            pid,
            profile_dir,
            _permit: permit,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn profile_dir(&self) -> &Path {
        &self.profile_dir
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self.child.as_mut() {
            Some(c) => c.try_wait(),
            None => Ok(None),
        }
    }

    pub fn wait_with_deadline(
        mut self,
        deadline: Instant,
        waiting_for: &str,
    ) -> Result<Output, String> {
        let mut stdout_pipe = self.child.as_mut().and_then(|c| c.stdout.take());
        let mut stderr_pipe = self.child.as_mut().and_then(|c| c.stderr.take());

        let stdout_thread = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(pipe) = &mut stdout_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });
        let stderr_thread = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(pipe) = &mut stderr_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });

        loop {
            let exited = {
                let child = self.child.as_mut().expect("guarded child present");
                child.try_wait().map_err(|err| {
                    format!("try_wait failed while waiting for {waiting_for}: {err}")
                })?
            };
            if let Some(status) = exited {
                self.child = None;
                let stdout = stdout_thread.join().unwrap_or_default();
                let stderr = stderr_thread.join().unwrap_or_default();
                drop(self);
                return Ok(Output {
                    status,
                    stdout,
                    stderr,
                });
            }
            if Instant::now() >= deadline {
                drop(self);
                let _ = stdout_thread.join();
                let _ = stderr_thread.join();
                return Err(format!(
                    "headless browser test timed out while waiting for: {waiting_for}"
                ));
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

impl Drop for HeadlessBrowserGuard {
    fn drop(&mut self) {
        kill_process_tree(self.pid, &mut self.child);
        for _ in 0..5 {
            if !self.profile_dir.exists() {
                break;
            }
            if std::fs::remove_dir_all(&self.profile_dir).is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// Shared whole-test upper limit (2 minutes) for headless-browser tests.
pub struct HeadlessTestBudget {
    deadline: Instant,
}

impl Default for HeadlessTestBudget {
    fn default() -> Self {
        Self::new()
    }
}

impl HeadlessTestBudget {
    pub fn new() -> Self {
        Self {
            deadline: Instant::now() + HEADLESS_TEST_TIMEOUT,
        }
    }

    pub fn run_browser(&self, browser_bin: &str, args: &[&str], waiting_for: &str) -> Output {
        if Instant::now() >= self.deadline {
            panic!("headless browser test timed out while waiting for: {waiting_for}");
        }
        let profile_dir = unique_browser_profile_dir("run");
        let user_data_arg = format!("--user-data-dir={}", profile_dir.display());
        let mut full_args: Vec<&str> = Vec::with_capacity(args.len() + 2);
        full_args.push(&user_data_arg);
        full_args.push("--disable-dev-shm-usage");
        full_args.extend_from_slice(scratch_browser_args(cfg!(target_os = "macos")));
        full_args.extend_from_slice(args);

        let guard = HeadlessBrowserGuard::spawn(browser_bin, &full_args, profile_dir)
            .expect("spawn headless chromium");
        guard
            .wait_with_deadline(self.deadline, waiting_for)
            .unwrap_or_else(|msg| panic!("{msg}"))
    }

    pub fn run_browser_owned(
        &self,
        browser_bin: &str,
        args: &[String],
        waiting_for: &str,
    ) -> Output {
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run_browser(browser_bin, &refs, waiting_for)
    }
}

/// Minimal loopback Chrome DevTools Protocol (CDP) session backed by `HeadlessBrowserGuard`.
/// Dropping the session terminates Chromium and removes its temporary profile directory.
pub struct CdpSession {
    _guard: HeadlessBrowserGuard,
    stream: TcpStream,
    next_id: u64,
    page_errors: Vec<String>,
    has_navigated: bool,
}
impl CdpSession {
    /// Launch headless Chromium with `--remote-debugging-port=0` and attach to its page target.
    pub fn launch(browser_bin: &str, deadline: Instant) -> Result<Self, String> {
        Self::launch_profile(browser_bin, deadline, false, global_browser_limiter().acquire())
    }

    /// Share a single timeout across browser startup and the test's viewports.
    /// Other tests holding the two browser slots have their own time budgets.
    pub fn launch_for_test(browser_bin: &str) -> Result<(Self, Instant), String> {
        let (permit, deadline) = global_browser_limiter().test_slot();
        let session = Self::launch_profile(browser_bin, deadline, false, permit)?;
        Ok((session, deadline))
    }

    /// Start a disposable browser with Chromium's sandbox intact for the local test tool.
    pub fn launch_isolated(browser_bin: &str, deadline: Instant) -> Result<Self, String> {
        Self::launch_profile(browser_bin, deadline, true, global_browser_limiter().acquire())
    }

    fn launch_profile(
        browser_bin: &str,
        deadline: Instant,
        isolated: bool,
        permit: BrowserPermit<'static>,
    ) -> Result<Self, String> {
        let profile_dir = unique_browser_profile_dir(if isolated { "browser" } else { "cdp" });
        if isolated {
            // Never reopen an old profile after a crash or a reused process id.
            std::fs::create_dir(&profile_dir)
                .map_err(|err| format!("Could not create an empty browser profile: {err}"))?;
        }
        let user_data_arg = format!("--user-data-dir={}", profile_dir.display());
        let mut args = vec![
            user_data_arg.as_str(),
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            "--disable-dev-shm-usage",
            "--remote-debugging-port=0",
            "--window-size=1280,800",
        ];
        args.extend_from_slice(scratch_browser_args(cfg!(target_os = "macos")));
        if !isolated && cfg!(target_os = "linux") {
            args.push("--no-sandbox");
        }
        args.push("about:blank");
        let mut guard = HeadlessBrowserGuard::spawn_with_permit(browser_bin, &args, profile_dir, permit)
            .map_err(|err| format!("failed to spawn headless browser: {err}"))?;

        let port = wait_for_devtools_port(&mut guard, deadline)?;
        let ws_path = wait_for_page_ws_path(port, deadline)?;
        let stream = connect_ws_loopback(port, &ws_path, deadline)?;

        let mut session = Self {
            _guard: guard,
            stream,
            next_id: 1,
            page_errors: Vec::new(),
            has_navigated: false,
        };
        session.send_command("Page.enable", json!({}), deadline, "Page.enable")?;
        session.send_command("Runtime.enable", json!({}), deadline, "Runtime.enable")?;
        Ok(session)
    }

    /// Send a CDP command and wait for its matching response before `deadline`.
    pub fn send_command(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
        waiting_for: &str,

    ) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = serde_json::to_string(&json!({
            "id": id,
            "method": method,
            "params": params,
        }))
        .map_err(|err| format!("serialize CDP command {method}: {err}"))?;

        ws_write_frame(&mut self.stream, 0x1, payload.as_bytes())
            .map_err(|err| format!("CDP write {method} failed: {err}"))?;

        loop {
            let text = ws_read_text_message(&mut self.stream, deadline, waiting_for)?;
            let msg: Value = serde_json::from_str(&text)
                .map_err(|err| format!("invalid CDP JSON for {method}: {err}"))?;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = msg.get("error") {
                    return Err(format!("CDP {method} error ({waiting_for}): {err}"));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            self.record_cdp_event(&msg);
        }
    }
    /// Navigate to `url` and wait until `Page.domContentEventFired` arrives before `deadline`.
    pub fn navigate_and_wait_dom_ready(
        &mut self,
        url: &str,
        deadline: Instant,
        waiting_for: &str,
    ) -> Result<(), String> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = serde_json::to_string(&json!({
            "id": id,
            "method": "Page.navigate",
            "params": { "url": url },
        }))
        .map_err(|err| format!("serialize Page.navigate: {err}"))?;

        ws_write_frame(&mut self.stream, 0x1, payload.as_bytes())
            .map_err(|err| format!("CDP write Page.navigate failed: {err}"))?;

        let mut got_response = false;
        let mut got_dom_ready = false;
        while !(got_response && got_dom_ready) {
            let text = ws_read_text_message(&mut self.stream, deadline, waiting_for)?;
            let msg: Value = serde_json::from_str(&text)
                .map_err(|err| format!("invalid CDP JSON during navigate ({waiting_for}): {err}"))?;
            if msg.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(err) = msg.get("error") {
                    return Err(format!("CDP Page.navigate error ({waiting_for}): {err}"));
                }
                if let Some(err_text) = msg
                    .get("result")
                    .and_then(|r| r.get("errorText"))
                    .and_then(Value::as_str)
                {
                    return Err(format!("Page.navigate failed ({waiting_for}): {err_text}"));
                }
                got_response = true;
            } else if msg.get("method").and_then(Value::as_str) == Some("Page.domContentEventFired")
            {
                got_dom_ready = true;
            } else {
                self.record_cdp_event(&msg);
            }
        }
        Ok(())
    }

    /// Evaluate a JS expression (awaiting Promises) and return its serialized value.
    pub fn eval_promise(
        &mut self,
        expression: &str,
        deadline: Instant,
        waiting_for: &str,
    ) -> Result<Value, String> {
        let res = self.send_command(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "awaitPromise": true,
                "returnByValue": true,
            }),
            deadline,
            waiting_for,
        )?;
        if let Some(exc) = res.get("exceptionDetails") {
            return Err(format!(
                "JS exception while waiting for {waiting_for}: {exc}"
            ));
        }
        Ok(res
            .get("result")
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    /// Open `url` at the given viewport size and color scheme, wait until `expression`
    /// evaluates to a truthy JS value (at most `timeout`), and return that value.
    /// Fails immediately if the page reports an uncaught JS exception or unhandled rejection,
    /// or if `timeout` elapses; error messages always include `state_name`, size, and scheme.
    pub fn open_and_wait(
        &mut self,
        url: &str,
        width: u32,
        height: u32,
        dark: bool,
        expression: &str,
        state_name: &str,
        timeout: Duration,
    ) -> Result<Value, String> {
        let nav_deadline = Instant::now() + timeout.max(Duration::from_secs(15));
        let scheme = if dark { "dark" } else { "light" };
        let context = format!("{state_name} ({width}x{height} {scheme})");

        if self.has_navigated {
            // Clear any per-origin storage from a previous page before leaving it.
            let _ = self.eval_promise(
                "try { localStorage.clear(); sessionStorage.clear(); } catch (_) {} true",
                nav_deadline,
                "clear storage before reset",
            );
            self.page_errors.clear();
            self.navigate_and_wait_dom_ready(
                "about:blank",
                nav_deadline,
                &format!("reset before {context}"),
            )?;
        }
        self.page_errors.clear();

        self.send_command(
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": width,
                "height": height,
                "deviceScaleFactor": 1,
                "mobile": width < 600,
            }),
            nav_deadline,
            &format!("set viewport for {context}"),
        )?;
        self.send_command(
            "Emulation.setEmulatedMedia",
            json!({
                "features": [{
                    "name": "prefers-color-scheme",
                    "value": scheme,
                }]
            }),
            nav_deadline,
            &format!("set color scheme for {context}"),
        )?;

        self.navigate_and_wait_dom_ready(url, nav_deadline, &context)?;
        self.has_navigated = true;
        let wait_deadline = Instant::now() + timeout;
        self.wait_for_expression(expression, state_name, width, height, dark, wait_deadline, timeout)
    }

    /// Wait on the currently open page until `expression` evaluates to a truthy JS value.
    pub fn wait_for_expression(
        &mut self,
        expression: &str,
        state_name: &str,
        width: u32,
        height: u32,
        dark: bool,
        deadline: Instant,
        timeout: Duration,
    ) -> Result<Value, String> {
        let scheme = if dark { "dark" } else { "light" };
        let context = format!("{state_name} ({width}x{height} {scheme})");

        loop {
            if !self.page_errors.is_empty() {
                let joined = self.page_errors.join("; ");
                return Err(format!(
                    "page reported error while waiting for {context}: {joined}"
                ));
            }

            let rpc_deadline = deadline.max(Instant::now() + Duration::from_secs(5));
            let eval_res = self.eval_promise(expression, rpc_deadline, &context);
            match eval_res {
                Ok(val) => {
                    if !self.page_errors.is_empty() {
                        let joined = self.page_errors.join("; ");
                        return Err(format!(
                            "page reported error while waiting for {context}: {joined}"
                        ));
                    }
                    if is_js_truthy(&val) {
                        return Ok(val);
                    }
                }
                Err(err) => {
                    if !self.page_errors.is_empty() {
                        let joined = self.page_errors.join("; ");
                        return Err(format!(
                            "page reported error while waiting for {context}: {joined}"
                        ));
                    }
                    let transient_nav = err.contains("Inspected target navigated or closed")
                        || err.contains("Execution context was destroyed")
                        || err.contains("Cannot find context with specified id");
                    if !transient_nav {
                        return Err(err);
                    }
                }
            }

            let now = Instant::now();
            if now >= deadline {
                let state = self.eval_promise(
                    r#"({
                      ready: document.readyState,
                      title: document.title.slice(0, 60),
                      main: !!document.querySelector('#main-content > *'),
                      missing: performance.getEntriesByType('resource')
                        .filter(r => ['script','link'].includes(r.initiatorType) &&
                          (r.responseStatus >= 400 || !r.decodedBodySize))
                        .map(r => new URL(r.name).pathname.split('/').pop()).slice(0, 5)
                    })"#,
                    Instant::now() + Duration::from_secs(1), "page diagnostics",
                ).unwrap_or(Value::Null);
                return Err(format!(
                    "timed out after {:.1}s waiting for {context} ({state})",
                    timeout.as_secs_f32()
                ));
            }
            let sleep_for = deadline
                .saturating_duration_since(now)
                .min(Duration::from_millis(50));
            thread::sleep(sleep_for);
        }
    }

    fn record_cdp_event(&mut self, msg: &Value) {
        if msg.get("method").and_then(Value::as_str) == Some("Runtime.exceptionThrown") {
            let details = msg
                .get("params")
                .and_then(|p| p.get("exceptionDetails"));
            let text = details
                .and_then(|d| {
                    d.get("exception")
                        .and_then(|e| e.get("description"))
                        .and_then(Value::as_str)
                        .or_else(|| d.get("text").and_then(Value::as_str))
                })
                .unwrap_or("uncaught page exception");
            self.page_errors.push(text.to_string());
        }
    }

    /// Capture the current viewport as PNG bytes.
    pub fn capture_png(&mut self, deadline: Instant, waiting_for: &str) -> Result<Vec<u8>, String> {
        let res = self.send_command(
            "Page.captureScreenshot",
            json!({ "format": "png" }),
            deadline,
            waiting_for,
        )?;
        let b64 = res
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Page.captureScreenshot missing data for {waiting_for}"))?;
        decode_base64(b64)
    }
}

fn wait_for_devtools_port(guard: &mut HeadlessBrowserGuard, deadline: Instant) -> Result<u16, String> {
    let port_file = guard.profile_dir().join("DevToolsActivePort");
    loop {
        if let Ok(content) = std::fs::read_to_string(&port_file) {
            if let Some(first_line) = content.lines().next() {
                if let Ok(port) = first_line.trim().parse::<u16>() {
                    if port > 0 {
                        return Ok(port);
                    }
                }
            }
        }
        if let Ok(Some(status)) = guard.try_wait() {
            return Err(format!(
                "headless browser exited before DevToolsActivePort was ready (status {status})"
            ));
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for DevToolsActivePort".to_string());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_page_ws_path(port: u16, deadline: Instant) -> Result<String, String> {
    loop {
        if let Ok(body) = http_get_loopback(port, "/json/list") {
            if let Ok(Value::Array(targets)) = serde_json::from_str::<Value>(&body) {
                for target in targets {
                    if target.get("type").and_then(Value::as_str) == Some("page") {
                        if let Some(ws_url) =
                            target.get("webSocketDebuggerUrl").and_then(Value::as_str)
                        {
                            if let Some(path) = ws_url
                                .strip_prefix("ws://")
                                .and_then(|rest| rest.find('/').map(|idx| rest[idx..].to_string()))
                            {
                                return Ok(path);
                            }
                        }
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            return Err("timed out waiting for CDP page target in /json/list".to_string());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn http_get_loopback(port: u16, path: &str) -> io::Result<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    stream.flush()?;

    let mut header_buf = Vec::new();
    let mut byte = [0u8; 1];
    while !header_buf.ends_with(b"\r\n\r\n") {
        let n = stream.read(&mut byte)?;
        if n == 0 {
            break;
        }
        header_buf.push(byte[0]);
    }
    let header_str = String::from_utf8_lossy(&header_buf);
    let content_len = header_str.lines().find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("content-length") {
            v.trim().parse::<usize>().ok()
        } else {
            None
        }
    });

    let mut body = Vec::new();
    if let Some(len) = content_len {
        body.resize(len, 0);
        stream.read_exact(&mut body)?;
    } else {
        stream.read_to_end(&mut body)?;
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

fn connect_ws_loopback(port: u16, ws_path: &str, deadline: Instant) -> Result<TcpStream, String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))
        .map_err(|err| format!("connect CDP websocket failed: {err}"))?;
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|err| format!("set CDP read timeout failed: {err}"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|err| format!("set CDP write timeout failed: {err}"))?;

    let req = format!(
        "GET {ws_path} HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|err| format!("send CDP handshake failed: {err}"))?;
    stream
        .flush()
        .map_err(|err| format!("flush CDP handshake failed: {err}"))?;

    let mut hdr = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        if Instant::now() >= deadline {
            return Err("timed out waiting for CDP websocket handshake".to_string());
        }
        match stream.read(&mut byte) {
            Ok(0) => return Err("CDP closed connection during websocket handshake".to_string()),
            Ok(_) => {
                hdr.push(byte[0]);
                if hdr.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(err) => return Err(format!("read CDP handshake failed: {err}")),
        }
    }
    let hdr_str = String::from_utf8_lossy(&hdr);
    if !hdr_str.starts_with("HTTP/1.1 101") {
        return Err(format!("unexpected CDP handshake response: {hdr_str}"));
    }
    Ok(stream)
}

fn ws_write_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut header = Vec::with_capacity(14);
    header.push(0x80 | (opcode & 0x0f));
    let len = payload.len();
    if len <= 125 {
        header.push(0x80 | (len as u8));
    } else if len <= 65_535 {
        header.push(0x80 | 126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(0x80 | 127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    header.extend_from_slice(&mask);
    stream.write_all(&header)?;

    let mut masked = Vec::with_capacity(len);
    for (i, &b) in payload.iter().enumerate() {
        masked.push(b ^ mask[i & 3]);
    }
    stream.write_all(&masked)?;
    stream.flush()
}

fn read_exact_with_deadline(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
    waiting_for: &str,
) -> Result<(), String> {
    let mut offset = 0;
    while offset < buf.len() {
        if Instant::now() >= deadline {
            return Err(format!("CDP timed out while waiting for: {waiting_for}"));
        }
        match stream.read(&mut buf[offset..]) {
            Ok(0) => {
                return Err(format!(
                    "CDP connection closed while waiting for: {waiting_for}"
                ))
            }
            Ok(n) => offset += n,
            Err(err)
                if err.kind() == io::ErrorKind::WouldBlock
                    || err.kind() == io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(err) => {
                return Err(format!(
                    "CDP read failed while waiting for {waiting_for}: {err}"
                ))
            }
        }
    }
    Ok(())
}

fn ws_read_text_message(
    stream: &mut TcpStream,
    deadline: Instant,
    waiting_for: &str,
) -> Result<String, String> {
    let mut message = Vec::new();
    let mut in_text = false;
    loop {
        let mut head = [0u8; 2];
        read_exact_with_deadline(stream, &mut head, deadline, waiting_for)?;
        let fin = (head[0] & 0x80) != 0;
        let opcode = head[0] & 0x0f;
        let masked = (head[1] & 0x80) != 0;
        let len_code = head[1] & 0x7f;

        let payload_len: usize = if len_code <= 125 {
            len_code as usize
        } else if len_code == 126 {
            let mut ext = [0u8; 2];
            read_exact_with_deadline(stream, &mut ext, deadline, waiting_for)?;
            u16::from_be_bytes(ext) as usize
        } else {
            let mut ext = [0u8; 8];
            read_exact_with_deadline(stream, &mut ext, deadline, waiting_for)?;
            u64::from_be_bytes(ext) as usize
        };

        let mut mask = [0u8; 4];
        if masked {
            read_exact_with_deadline(stream, &mut mask, deadline, waiting_for)?;
        }

        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            read_exact_with_deadline(stream, &mut payload, deadline, waiting_for)?;
        }
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
        }

        match opcode {
            0x1 => {
                message.clear();
                message.extend_from_slice(&payload);
                in_text = true;
                if fin {
                    return String::from_utf8(message)
                        .map_err(|err| format!("CDP UTF-8 error for {waiting_for}: {err}"));
                }
            }
            0x0 if in_text => {
                message.extend_from_slice(&payload);
                if fin {
                    return String::from_utf8(message)
                        .map_err(|err| format!("CDP UTF-8 error for {waiting_for}: {err}"));
                }
            }
            0x9 => {
                // Ping -> reply with Pong.
                let _ = ws_write_frame(stream, 0xA, &payload);
            }
            0xA => {
                // Pong -> ignore.
            }
            0x8 => {
                return Err(format!(
                    "CDP websocket closed by browser while waiting for: {waiting_for}"
                ));
            }
            _ => {}
        }
    }
}

/// Decode standard base64 (ignoring ASCII whitespace).
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    for chunk in bytes.chunks_exact(4) {
        let a = val(chunk[0]).ok_or_else(|| "invalid base64 char".to_string())?;
        let b = val(chunk[1]).ok_or_else(|| "invalid base64 char".to_string())?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = val(chunk[2]).ok_or_else(|| "invalid base64 char".to_string())?;
            out.push((b << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = val(chunk[3]).ok_or_else(|| "invalid base64 char".to_string())?;
                out.push((c << 6) | d);
            }
        }
    }
    Ok(out)
}

fn is_js_truthy(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0 && !f.is_nan()).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    fn spawn_html_server(html: &'static [u8]) -> (SocketAddr, Arc<AtomicBool>, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test html server");
        let addr = listener.local_addr().expect("local addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let join = thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
                let mut req_line = String::new();
                if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                    continue;
                }
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0
                        || line == "\r\n"
                        || line == "\n"
                    {
                        break;
                    }
                }
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    html.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.write_all(html);
                let _ = stream.flush();
            }
        });
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT)
            .expect("test html server ready");
        (addr, stop, join)
    }

    fn stop_html_server(addr: SocketAddr, stop: Arc<AtomicBool>, join: thread::JoinHandle<()>) {
        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        let _ = join.join();
    }

    #[test]
    fn disposable_mac_browsers_use_an_in_memory_keychain() {
        for mac in [false, true] {
            let args = scratch_browser_args(mac);
            assert_eq!(args.contains(&"--use-mock-keychain"), mac);
            assert!(args.contains(&"--disable-sync"));
            assert!(args.contains(&"--disable-background-networking"));
            assert!(!args.contains(&"--no-sandbox"));
        }
    }

    #[test]
    fn browser_limiter_caps_concurrent_holders() {
        let limit = 2;
        let total_workers = 8;
        let limiter = Arc::new(BrowserLimiter::new(limit));
        let active = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let completed = Arc::new(AtomicUsize::new(0));

        let mut handles = Vec::with_capacity(total_workers);
        for _ in 0..total_workers {
            let limiter = Arc::clone(&limiter);
            let active = Arc::clone(&active);
            let max_seen = Arc::clone(&max_seen);
            let completed = Arc::clone(&completed);
            handles.push(thread::spawn(move || {
                let _permit = limiter.acquire();
                let now_active = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_seen.fetch_max(now_active, Ordering::SeqCst);
                assert!(
                    now_active <= limit,
                    "concurrent holders {now_active} exceeded limit {limit}"
                );
                thread::sleep(Duration::from_millis(30));
                active.fetch_sub(1, Ordering::SeqCst);
                completed.fetch_add(1, Ordering::SeqCst);
            }));
        }
        for h in handles {
            h.join().expect("worker thread panicked");
        }
        assert_eq!(completed.load(Ordering::SeqCst), total_workers);
        assert_eq!(limiter.active(), 0);
        assert!(
            max_seen.load(Ordering::SeqCst) <= limit,
            "max concurrent holders {} exceeded limit {limit}",
            max_seen.load(Ordering::SeqCst)
        );
    }

    #[test]
    fn queued_tests_get_their_browser_budget_when_the_slot_is_free() {
        let limiter = BrowserLimiter::new(1);
        let busy = limiter.acquire();
        thread::scope(|scope| {
            let (started, ready) = std::sync::mpsc::sync_channel(0);
            let limiter = &limiter;
            let queued = scope.spawn(move || {
                started.send(()).unwrap();
                let (_permit, deadline) = limiter.test_slot();
                deadline
            });
            ready.recv().unwrap();
            thread::sleep(Duration::from_millis(20));
            let released = Instant::now();
            drop(busy);
            let deadline = queued.join().unwrap();
            assert!(deadline >= released + HEADLESS_TEST_TIMEOUT);
            assert!(deadline <= Instant::now() + HEADLESS_TEST_TIMEOUT);
        });
        assert_eq!(limiter.active(), 0);
    }

    #[test]
    fn open_and_wait_handles_arriving_state_timeout_and_page_error() {
        let Some(browser_bin) = find_headless_browser() else {
            return;
        };

        let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
        let mut session = CdpSession::launch(browser_bin, deadline).expect("launch CDP session");

        // 1. State that arrives asynchronously -> returns its value.
        let arriving_html = br#"<!doctype html><html><body>
            <div id="status">waiting</div>
            <script>
                setTimeout(() => {
                    const el = document.getElementById("status");
                    el.textContent = "ready";
                    window.__doneValue = { state: "ready", count: 3 };
                }, 60);
            </script>
        </body></html>"#;
        let (addr1, stop1, join1) = spawn_html_server(arriving_html);
        let val = session
            .open_and_wait(
                &format!("http://{addr1}/"),
                800,
                600,
                false,
                "window.__doneValue || null",
                "delayed ready value",
                Duration::from_secs(15),
            )
            .expect("arriving state should succeed");
        assert_eq!(val["state"], "ready");
        assert_eq!(val["count"], 3);
        stop_html_server(addr1, stop1, join1);

        // 2. State that never comes -> fails within its limit and names the state, size, and scheme.
        let never_html = br#"<!doctype html><html><body><div id="status">stuck</div></body></html>"#;
        let (addr2, stop2, join2) = spawn_html_server(never_html);
        let start = Instant::now();
        let err = session
            .open_and_wait(
                &format!("http://{addr2}/"),
                390,
                844,
                true,
                "Boolean(document.getElementById('never-appears'))",
                "missing widget state",
                Duration::from_millis(600),
            )
            .expect_err("never-arriving state must fail");
        let elapsed = start.elapsed();
        stop_html_server(addr2, stop2, join2);
        assert!(
            elapsed < Duration::from_secs(10),
            "timeout took too long: {elapsed:?}"
        );
        assert!(
            err.contains("missing widget state") && err.contains("390x844") && err.contains("dark"),
            "timeout error must name state, size, and scheme; got: {err}"
        );

        // 3. Page that reports an uncaught error -> fails and names the state and error.
        let error_html = br#"<!doctype html><html><body>
            <script>
                setTimeout(() => { throw new Error("boom from test page"); }, 20);
            </script>
        </body></html>"#;
        let (addr3, stop3, join3) = spawn_html_server(error_html);
        let page_err = session
            .open_and_wait(
                &format!("http://{addr3}/"),
                1280,
                800,
                false,
                "Boolean(window.__neverSet)",
                "erroring page state",
                Duration::from_secs(10),
            )
            .expect_err("page error must fail open_and_wait");
        stop_html_server(addr3, stop3, join3);
        assert!(
            page_err.contains("erroring page state")
                && page_err.contains("1280x800")
                && page_err.contains("light")
                && page_err.contains("boom from test page"),
            "page error must name state, size, scheme, and exception; got: {page_err}"
        );
    }
}
