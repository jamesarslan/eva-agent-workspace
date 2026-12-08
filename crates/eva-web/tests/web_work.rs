#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewScenario, PreviewServer};
use serde_json::Value;

fn parse_viewport(viewport: &str) -> (u32, u32) {
    let (w, h) = viewport.split_once(',').expect("viewport must be W,H");
    (
        w.trim().parse::<u32>().expect("viewport width"),
        h.trim().parse::<u32>().expect("viewport height"),
    )
}

fn launch_cdp_session(browser_bin: &str) -> CdpSession {
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    CdpSession::launch(browser_bin, deadline).expect("launch headless CDP session")
}

fn spawn_preview_ready(scenario: PreviewScenario) -> eva_web::preview::PreviewHandle {
    let server =
        PreviewServer::bind_with_scenario("127.0.0.1:0", scenario).expect("bind loopback preview");
    let handle = server.spawn();
    wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("preview server ready");
    handle
}

fn http_request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> (String, String, String) {
    let mut stream = TcpStream::connect(addr).expect("connect to loopback preview");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let payload = body.unwrap_or("");
    let req = if body.is_some() {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
    };
    stream.write_all(req.as_bytes()).expect("write request");

    let mut raw = String::new();
    stream.read_to_string(&mut raw).expect("read response");
    let (head, resp_body) = raw
        .split_once("\r\n\r\n")
        .expect("HTTP response should have header/body separator");
    let status = head.lines().next().unwrap_or("").to_string();
    (status, head.to_string(), resp_body.to_string())
}

fn http_get(addr: SocketAddr, path: &str) -> (String, String, String) {
    http_request(addr, "GET", path, None)
}

fn http_post(addr: SocketAddr, path: &str, json_body: &str) -> (String, String, String) {
    http_request(addr, "POST", path, Some(json_body))
}

fn http_delete(addr: SocketAddr, path: &str) -> (String, String, String) {
    http_request(addr, "DELETE", path, None)
}

// ---------------------------------------------------------------------------
// Streaming RecordingProxy (streams SSE chunks live without buffering to EOF)
// ---------------------------------------------------------------------------

struct RecordingProxy {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl RecordingProxy {
    fn start(
        upstream: SocketAddr,
        injected_script_path: Option<&str>,
        script_body: Option<String>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind recording proxy");
        let addr = listener.local_addr().expect("proxy addr");
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let sp_owned = injected_script_path.map(str::to_string);
        let sb_owned = script_body;

        let join = thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                let Ok((mut client, _)) = listener.accept() else {
                    break;
                };
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let sp = sp_owned.clone();
                let sb = sb_owned.clone();
                thread::spawn(move || {
                    let _ = handle_proxy_conn(&mut client, upstream, sp.as_deref(), sb.as_deref());
                });
            }
        });

        let proxy = Self {
            addr,
            stop,
            join: Some(join),
        };
        wait_for_http_ready(proxy.addr, "/index.html", DEFAULT_SERVER_READY_TIMEOUT)
            .expect("recording proxy ready");
        proxy
    }

    fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn handle_proxy_conn(
    client: &mut TcpStream,
    upstream: SocketAddr,
    injected_script_path: Option<&str>,
    script_body: Option<&str>,
) -> std::io::Result<()> {
    let mut reader = BufReader::new(client.try_clone()?);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0].to_string();
    let target = parts[1].to_string();

    let mut headers = Vec::new();
    let mut content_len: usize = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("content-length:") {
            content_len = rest.trim().parse().unwrap_or(0);
        }
        if !lower.starts_with("connection:") && !lower.starts_with("accept-encoding:") {
            headers.push(line);
        }
    }
    let mut req_body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut req_body)?;
    }

    if let (Some(sp), Some(sb)) = (injected_script_path, script_body) {
        if target == sp {
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/javascript; charset=utf-8\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                sb.len(),
                eva_web::CSP
            );
            client.write_all(resp.as_bytes())?;
            client.write_all(sb.as_bytes())?;
            client.flush()?;
            return Ok(());
        }
    }

    let mut up = TcpStream::connect(upstream)?;
    up.write_all(format!("{method} {target} HTTP/1.1\r\n").as_bytes())?;
    for h in &headers {
        up.write_all(h.as_bytes())?;
    }
    up.write_all(b"Connection: close\r\n\r\n")?;
    if !req_body.is_empty() {
        up.write_all(&req_body)?;
    }
    up.flush()?;

    // Read response header first so SSE streams can be forwarded live without buffering.
    let mut up_reader = BufReader::new(up);
    let mut head_lines = Vec::new();
    let mut is_sse = false;
    let mut status_code: u16 = 0;
    loop {
        let mut line = String::new();
        if up_reader.read_line(&mut line)? == 0 {
            break;
        }
        if head_lines.is_empty() {
            status_code = line
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse().ok())
                .unwrap_or(0);
        }
        if line.to_ascii_lowercase().starts_with("content-type:")
            && line.to_ascii_lowercase().contains("text/event-stream")
        {
            is_sse = true;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        head_lines.push(line);
    }

    if is_sse {
        for l in &head_lines {
            client.write_all(l.as_bytes())?;
        }
        client.write_all(b"\r\n")?;
        client.flush()?;
        let mut buf = [0u8; 1024];
        loop {
            match up_reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if client.write_all(&buf[..n]).is_err() || client.flush().is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        return Ok(());
    }

    let mut body = Vec::new();
    let _ = up_reader.read_to_end(&mut body);

    if let Some(sp) = injected_script_path {
        if (target == "/" || target == "/index.html") && status_code == 200 {
            let html = String::from_utf8_lossy(&body);
            let tag = format!("    <script type=\"module\" src=\"{sp}\"></script>\n  </body>");
            let modified = html.replacen("  </body>", &tag, 1);
            body = modified.into_bytes();
            let mut out_head = String::new();
            for (idx, line) in head_lines.iter().enumerate() {
                if idx == 0 {
                    out_head.push_str(line);
                    continue;
                }
                if line.to_ascii_lowercase().starts_with("content-length:") {
                    continue;
                }
                out_head.push_str(line);
            }
            out_head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
            client.write_all(out_head.as_bytes())?;
            client.write_all(&body)?;
            client.flush()?;
            return Ok(());
        }
    }

    for l in &head_lines {
        client.write_all(l.as_bytes())?;
    }
    client.write_all(b"\r\n")?;
    client.write_all(&body)?;
    client.flush()?;
    Ok(())
}

fn run_headless_driver_for_scenario(
    browser_bin: &str,
    scenario: PreviewScenario,
    initial_hash: &str,
    driver_name: &str,
    driver_js: &str,
    result_id: &str,
    viewports: &[(&str, bool)],
) {
    let wait_helper = r##"
const issues = [];
const origConsoleError = console.error.bind(console);
console.error = (...args) => {
  issues.push("console.error: " + args.map(String).join(" "));
  origConsoleError(...args);
};
window.addEventListener("error", (ev) => {
  issues.push("pageerror: " + (ev.message || String(ev.error || ev)));
});
window.addEventListener("unhandledrejection", (ev) => {
  issues.push("unhandledrejection: " + String(ev.reason || ev));
});
function waitForState(fn, label, maxMs = 15000) {
  try {
    const immediate = fn();
    if (immediate) return Promise.resolve(immediate);
  } catch (_err) {}
  return new Promise((resolve) => {
    let settled = false;
    const done = (val) => {
      if (settled) return;
      settled = true;
      observer.disconnect();
      clearInterval(poll);
      clearTimeout(timer);
      resolve(val);
    };
    const check = () => {
      try {
        const v = fn();
        if (v) done(v);
      } catch (_err) {}
    };
    const observer = new MutationObserver(check);
    observer.observe(document.documentElement, {
      childList: true,
      subtree: true,
      attributes: true,
      characterData: true,
    });
    const poll = setInterval(check, 50);
    const timer = setTimeout(() => {
      issues.push("timeout: " + label);
      done(null);
    }, maxMs);
    check();
  });
}
"##;
    let full_driver = format!(
        "{wait_helper}\n(async () => {{\n  try {{\n{driver_js}\n  }} catch (err) {{\n    issues.push(\"exception: \" + String(err && err.stack ? err.stack : err));\n  }}\n  const out = document.createElement(\"div\");\n  out.id = \"{result_id}\";\n  out.hidden = true;\n  out.textContent = issues.length ? \"FAIL: \" + issues.join(\" | \") : \"PASS\";\n  document.body.append(out);\n}})();\n"
    );

    let mut session = launch_cdp_session(browser_bin);
    let result_expr = format!(r#"document.getElementById({result_id:?})?.textContent || """#);
    for &(viewport, dark) in viewports {
        let (w, h) = parse_viewport(viewport);
        let handle = spawn_preview_ready(scenario);
        let proxy = RecordingProxy::start(handle.addr(), Some(driver_name), Some(full_driver.clone()));
        let url = format!("http://{}/{initial_hash}", proxy.addr);
        let wait_res = session.open_and_wait(
            &url,
            w,
            h,
            dark,
            &result_expr,
            result_id,
            DEFAULT_STATE_WAIT_TIMEOUT,
        );
        proxy.stop();
        handle.stop();
        let result_val = wait_res
            .unwrap_or_else(|err| panic!("{result_id} failed for {viewport} dark={dark}: {err}"));
        let result = result_val.as_str().unwrap_or("");
        assert_eq!(
            result, "PASS",
            "{result_id} failed for {viewport} dark={dark}: {result}"
        );
    }
    drop(session);
}

// ---------------------------------------------------------------------------
// 1. Static CSP & Craft Gate Test
// ---------------------------------------------------------------------------

fn contains_hex_color(css: &str) -> Option<String> {
    let bytes = css.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' {
            let start = i;
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_hexdigit() {
                j += 1;
            }
            let len = j - (i + 1);
            let next_ok = j == bytes.len() || !bytes[j].is_ascii_alphanumeric();
            if matches!(len, 3 | 4 | 6 | 8) && next_ok {
                return Some(css[start..j].to_string());
            }
        }
        i += 1;
    }
    None
}

fn contains_px_font_size(css: &str) -> Option<String> {
    for line in css.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(pos) = lower.find("font-size:") {
            let val = &lower[pos + "font-size:".len()..];
            let end = val.find(';').unwrap_or(val.len());
            if val[..end].contains("px") {
                return Some(line.trim().to_string());
            }
        }
    }
    None
}

#[test]
fn work_assets_obey_csp_and_craft_rules() {
    let js_asset = eva_web::asset("ui/view-work.js").expect("ui/view-work.js must be embedded");
    let css_asset = eva_web::asset("css/work.css").expect("css/work.css must be embedded");
    let js = std::str::from_utf8(js_asset.bytes).expect("view-work.js utf-8");
    let css = std::str::from_utf8(css_asset.bytes).expect("work.css utf-8");

    let forbidden_both = [
        ".style.",
        "style=",
        "cssText",
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "http://",
        "https://",
    ];
    for needle in forbidden_both {
        assert!(
            !js.contains(needle),
            "ui/view-work.js must not contain forbidden pattern `{needle}`"
        );
        assert!(
            !css.contains(needle),
            "css/work.css must not contain forbidden pattern `{needle}`"
        );
    }

    assert!(
        contains_hex_color(css).is_none(),
        "css/work.css must use tokens from tokens.css, found hex color: {:?}",
        contains_hex_color(css)
    );
    for forbidden_css in ["rgb(", "rgba(", "hsl(", "linear-gradient", "radial-gradient"] {
        assert!(
            !css.to_ascii_lowercase().contains(forbidden_css),
            "css/work.css must not contain `{forbidden_css}`"
        );
    }
    assert!(
        contains_px_font_size(css).is_none(),
        "css/work.css must not use raw px font-size: {:?}",
        contains_px_font_size(css)
    );

    // No emoji code points in view-work.js or work.css.
    for (name, src) in [("ui/view-work.js", js), ("css/work.css", css)] {
        for ch in src.chars() {
            let code = ch as u32;
            let is_emoji = (0x1F300..=0x1FAFF).contains(&code)
                || (0x2600..=0x26FF).contains(&code)
                || (0x2700..=0x27BF).contains(&code);
            assert!(!is_emoji, "{name} must not contain emoji U+{code:04X}");
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Preview API Routes & Status Codes Test
// ---------------------------------------------------------------------------

#[test]
fn preview_work_api_covers_all_routes_and_status_codes() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    // GET /api/local/presets
    let (status, _, body) = http_get(addr, "/api/local/presets");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let presets: Value = serde_json::from_str(&body).expect("presets JSON");
    assert_eq!(presets["sandbox"]["available"], true);
    assert_eq!(presets["sandbox"]["backend"], "bubblewrap");
    assert_eq!(presets["omp"]["presets"].as_array().unwrap().len(), 3);
    assert_eq!(presets["freehand"]["active_connection"], "vertex");
    let fh_conns = presets["freehand"]["connections"].as_array().unwrap();
    assert_eq!(fh_conns.len(), 4);
    assert!(fh_conns.iter().any(|c| c["id"] == "vertex" && c["active"] == true && c["ready"] == true));
    assert!(fh_conns.iter().any(|c| c["id"] == "chatgpt" && c["provider"] == "openai-responses"));
    assert!(presets["presets"].as_array().unwrap().iter().any(|p| p["harness"] == "claude"));
    assert!(presets["presets"].as_array().unwrap().iter().any(|p| p["harness"] == "codex"));

    // GET /api/local/work-sessions
    let (status, _, body) = http_get(addr, "/api/local/work-sessions");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let hub: Value = serde_json::from_str(&body).expect("hub JSON");
    assert_eq!(hub["work_level"]["level"], "balanced");
    assert_eq!(hub["needs_you"].as_array().unwrap().len(), 2);
    assert_eq!(hub["projects"].as_array().unwrap().len(), 2);
    assert!(hub["sessions"].as_array().unwrap().iter().any(|s| s["id"] == "ws_demo1"));
    assert!(hub["sessions"].as_array().unwrap().iter().any(|s| s["id"] == "ws_demo2"));

    // GET /api/local/work-sessions/{id} + ?after= + 404
    let (status, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo1");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let detail: Value = serde_json::from_str(&body).expect("detail JSON");
    assert_eq!(detail["session"]["harness"], "omp");
    assert_eq!(detail["session"]["sandbox_enabled"], true);
    assert_eq!(detail["pending_questions"].as_array().unwrap().len(), 1);
    assert_eq!(detail["pending_approvals"].as_array().unwrap().len(), 1);
    assert_eq!(detail["todos"].as_array().unwrap().len(), 3);
    let evs = detail["events"].as_array().unwrap();
    assert!(evs.iter().any(|e| e["kind"] == "proof" && e["payload"]["status"] == "unproven"));
    assert!(evs.iter().any(|e| e["kind"] == "thinking_delta"));
    assert!(evs.iter().any(|e| e["kind"] == "tool_start"));
    assert!(evs.iter().any(|e| e["kind"] == "tool_end"));

    let (status, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo1?after=5");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let after_detail: Value = serde_json::from_str(&body).expect("after detail JSON");
    assert!(after_detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["seq"].as_i64().unwrap_or(0) > 5));

    let (status, _, _) = http_get(addr, "/api/local/work-sessions/no_such_id");
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    // POST /api/local/work-sessions: 403 above_work_level, 400 invalid, 404 project, 409 sandbox, 201 ok
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_demo","harness":"omp","trust_mode":"experienced_engineer"}"#,
    );
    assert_eq!(status, "HTTP/1.1 403 Forbidden");
    let err403: Value = serde_json::from_str(&body).expect("403 JSON");
    assert_eq!(err403["code"], "above_work_level");
    assert_eq!(err403["command"], "eva level turbo");

    let (status, _, _) = http_post(addr, "/api/local/work-sessions", r#"{}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_missing"}"#,
    );
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_demo","harness":"unknown"}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");

    // 409 sandbox_unavailable when sandbox is toggled off in preview helper
    let (status, _, _) = http_post(addr, "/api/preview/work/sandbox", r#"{"available":false}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (status, _, body) = http_post(addr, "/api/local/work-sessions", r#"{"project_id":"p_demo"}"#);
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    let err409: Value = serde_json::from_str(&body).expect("409 JSON");
    assert_eq!(err409["code"], "sandbox_unavailable");
    let (status, _, _) = http_post(addr, "/api/preview/work/sandbox", r#"{"available":true}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");

    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_demo","harness":"omp","preset":"fast","trust_mode":"ask","advisor":true,"worktree":true,"prompt":"Check docs"}"#,
    );
    assert_eq!(status, "HTTP/1.1 201 Created");
    let created: Value = serde_json::from_str(&body).expect("201 JSON");
    assert_eq!(created["session"]["preset"], "fast");
    assert_eq!(created["session"]["worktree"], true);
    assert!(created["web_url"].as_str().unwrap().starts_with("/app/#/work/s/"));

    // POST /input (queue, deduplicate, steer, steer_unsupported, empty) + DELETE /queue/{i}
    let (status, _, _) = http_post(addr, "/api/local/work-sessions/ws_demo1/input", r#"{"mode":"queue","message":"  "}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");

    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/input",
        r#"{"mode":"queue","message":"Run lint too","submission_id":"sub-q1"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let q1: Value = serde_json::from_str(&body).expect("q1 JSON");
    assert_eq!(q1["deduplicated"], false);
    assert_eq!(q1["queue"].as_array().unwrap().len(), 1);

    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/input",
        r#"{"mode":"queue","message":"Run lint too","submission_id":"sub-q1"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let q1_dup: Value = serde_json::from_str(&body).expect("q1 dup JSON");
    assert_eq!(q1_dup["deduplicated"], true);
    assert_eq!(q1_dup["queue"].as_array().unwrap().len(), 1);

    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/input",
        r#"{"mode":"steer","message":"Focus on password check first"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let q2: Value = serde_json::from_str(&body).expect("q2 JSON");
    assert_eq!(q2["queue"].as_array().unwrap().len(), 2);

    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo2/input",
        r#"{"mode":"steer","message":"Change direction"}"#,
    );
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    let steer_err: Value = serde_json::from_str(&body).expect("steer err JSON");
    assert_eq!(steer_err["code"], "steer_unsupported");

    let (status, _, body) = http_delete(addr, "/api/local/work-sessions/ws_demo1/queue/0");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let removed: Value = serde_json::from_str(&body).expect("removed JSON");
    assert_eq!(removed["queue"].as_array().unwrap().len(), 1);

    let (status, _, _) = http_delete(addr, "/api/local/work-sessions/ws_demo1/queue/99");
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    let (status, _, _) = http_delete(addr, "/api/local/work-sessions/ws_demo1/queue/abc");
    assert_eq!(status, "HTTP/1.1 400 Bad Request");

    // POST /answer + /decide + /interrupt + /end
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/answer",
        r#"{"request_id":"q_demo1","answer":""}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/answer",
        r#"{"request_id":"q_demo1","answer":"At least 12 characters"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/answer",
        r#"{"request_id":"q_demo1","answer":"Again"}"#,
    );
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/decide",
        r#"{"request_id":"a_demo1","decision":"maybe"}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/decide",
        r#"{"request_id":"a_demo1","decision":"allow"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/decide",
        r#"{"request_id":"a_demo1","decision":"deny"}"#,
    );
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_demo1/interrupt", "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let intr: Value = serde_json::from_str(&body).expect("interrupt JSON");
    assert_eq!(intr["session"]["status"], "idle");

    // SSE stream test: replay + live event delivery on ws_demo1
    let mut sse_stream = TcpStream::connect(addr).expect("connect SSE");
    sse_stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    sse_stream
        .write_all(
            b"GET /api/local/work-sessions/ws_demo1/events?after=1 HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    let mut sse_reader = BufReader::new(sse_stream);
    let mut sse_head = String::new();
    loop {
        let mut line = String::new();
        sse_reader.read_line(&mut line).unwrap();
        if line == "\r\n" || line == "\n" || line.is_empty() {
            break;
        }
        sse_head.push_str(&line);
    }
    assert!(sse_head.starts_with("HTTP/1.1 200 OK"));
    assert!(sse_head.to_ascii_lowercase().contains("text/event-stream"));

    // Trigger a live input while SSE is connected and confirm it arrives over the stream.
    let live_seen = Arc::new(Mutex::new(false));
    let live_flag = Arc::clone(&live_seen);
    let addr_bg = addr;
    let poster = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        let (st, _, _) = http_post(
            addr_bg,
            "/api/local/work-sessions/ws_demo1/input",
            r#"{"mode":"send","message":"Ping from SSE test"}"#,
        );
        assert_eq!(st, "HTTP/1.1 200 OK");
    });

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut saw_ping = false;
    let mut saw_event_id = false;
    while Instant::now() < deadline {
        let mut line = String::new();
        match sse_reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                if line.starts_with(": ping") {
                    saw_ping = true;
                }
                if line.starts_with("id: ") {
                    saw_event_id = true;
                }
                if line.contains("Ping from SSE test") {
                    *live_flag.lock().unwrap() = true;
                    break;
                }
            }
            Err(_) => break,
        }
    }
    drop(sse_reader);
    poster.join().unwrap();
    assert!(saw_ping, "SSE stream should emit : ping");
    assert!(saw_event_id, "SSE stream should emit id: <seq> frames");
    assert!(*live_seen.lock().unwrap(), "SSE stream should deliver live events");

    // End session + 409 on ended session + 405 on unsupported method
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_demo2/end", "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let ended: Value = serde_json::from_str(&body).expect("end JSON");
    assert_eq!(ended["session"]["status"], "ended");

    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo2/input",
        r#"{"mode":"send","message":"After end"}"#,
    );
    assert_eq!(status, "HTTP/1.1 409 Conflict");

    let (status, _, _) = http_request(addr, "PUT", "/api/local/work-sessions/ws_demo2/end", Some("{}"));
    assert_eq!(status, "HTTP/1.1 405 Method Not Allowed");

    handle.stop();
}

// ---------------------------------------------------------------------------
// 3. Headless Chromium Tests
// ---------------------------------------------------------------------------

#[test]
fn work_hub_needs_you_sandbox_and_launcher_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    await waitForState(
      () =>
        document.querySelector("#main-content h1")?.textContent.trim() === "Work" &&
        document.querySelector('[data-work-needs-strip="true"]') &&
        document.querySelector('[data-project-id="p_demo"]'),
      "Work hub loaded",
    );

    const primaryCount = document.querySelectorAll('#main-content .btn.primary').length;
    if (primaryCount > 1) issues.push("expected <=1 primary button on hub, found " + primaryCount);

    // Needs-you strip items link to #/work/s/ws_demo1
    const needLinks = Array.from(document.querySelectorAll('[data-work-needs-strip="true"] a.work-needs-item'));
    if (needLinks.length < 2) issues.push("expected 2 needs-you links, got " + needLinks.length);
    if (!needLinks.every((a) => a.getAttribute("href") === "#/work/s/ws_demo1")) {
      issues.push("needs-you links should point to #/work/s/ws_demo1");
    }

    // Project row shows branch, dirty mark, sandbox badge, active count, last profile
    const demoRow = document.querySelector('[data-project-id="p_demo"]');
    const demoText = demoRow?.textContent || "";
    if (!demoText.includes("Sandboxed")) issues.push("demo-repo missing Sandboxed badge");
    if (!demoText.includes("main")) issues.push("demo-repo missing git branch");
    if (!demoText.includes("uncommitted changes")) issues.push("demo-repo missing dirty mark");
    if (!demoText.includes("1 active session")) issues.push("demo-repo missing active session count");

    const webRow = document.querySelector('[data-project-id="p_web"]');
    if (!webRow?.textContent.includes("Host")) issues.push("web-app missing Host badge");

    // Project options dialog: exact sandbox copy + Bubblewrap backend + Off->On round-trip
    document.querySelector('[data-project-options="p_web"]')?.click();
    const optDlg = await waitForState(
      () => document.querySelector('dialog[data-work-dialog="project-options"][open]'),
      "project options dialog",
    );
    const exactCopy =
      "When on, agents can write only inside this project folder and a private temp folder; SSH keys and other projects stay hidden. Off by default.";
    if (!optDlg?.textContent.includes(exactCopy)) {
      issues.push("project options dialog missing exact sandbox copy");
    }
    if (!optDlg?.textContent.includes("Bubblewrap")) {
      issues.push("project options dialog missing detected Bubblewrap backend");
    }
    optDlg?.querySelector('[data-sandbox-value="on"]')?.click();
    await waitForState(
      () => document.querySelector('[data-project-id="p_web"]')?.textContent.includes("Sandboxed"),
      "web-app sandbox badge updated to Sandboxed",
    );
    optDlg?.querySelector('[data-sandbox-value="off"]')?.click();
    await waitForState(
      () => document.querySelector('[data-project-id="p_web"]')?.textContent.includes("Host"),
      "web-app sandbox badge restored to Host",
    );
    optDlg?.close();

    // Launcher dialog via split caret: harness filters presets, ceiling hint, 403 inline, then valid start
    document.querySelector('[data-work-launcher="p_demo"]')?.click();
    const launchDlg = await waitForState(
      () => document.querySelector('dialog[data-work-dialog="launcher"][open]'),
      "launcher dialog",
    );
    if (!launchDlg?.querySelector('[data-work-ceiling-hint="true"]')) {
      issues.push("missing work_level ceiling hint in launcher");
    }
    launchDlg?.querySelector('[data-harness="freehand"]')?.click();
    await waitForState(
      () => {
        const opts = Array.from(launchDlg.querySelectorAll('#work-launch-preset option')).map((o) => o.textContent);
        return opts.some((t) => t.includes("Vertex AI")) && opts.some((t) => t.includes("ChatGPT"));
      },
      "FreeHand presets filtered into select",
    );
    launchDlg?.querySelector('[data-harness="omp"]')?.click();
    await waitForState(
      () => {
        const opts = Array.from(launchDlg.querySelectorAll('#work-launch-preset option')).map((o) => o.value);
        return opts.includes("default") && opts.includes("fast") && opts.includes("deep");
      },
      "OMP presets restored",
    );

    // Blast-radius warning when Experienced Engineer + Sandbox Off (p_web)
    const projSel = launchDlg?.querySelector('#work-launch-project');
    if (projSel) {
      projSel.value = "p_web";
      projSel.dispatchEvent(new Event("change", { bubbles: true }));
    }
    launchDlg?.querySelector('[data-trust="experienced_engineer"]')?.click();
    await waitForState(
      () => launchDlg.querySelector('.work-launcher-warnings')?.textContent.includes("Higher blast radius"),
      "blast-radius warning for Experienced Engineer + Sandbox Off",
    );
    if (projSel) {
      projSel.value = "p_demo";
      projSel.dispatchEvent(new Event("change", { bubbles: true }));
    }

    // Choose Experienced Engineer -> 403 above_work_level shown inline as plain text
    launchDlg?.querySelector('[data-trust="experienced_engineer"]')?.click();
    launchDlg?.querySelector('[data-launcher-submit="true"]')?.click();
    const errBox = await waitForState(
      () => {
        const box = launchDlg.querySelector('[data-launcher-error="true"]');
        return box && box.textContent.includes("Turbo") ? box : null;
      },
      "403 above_work_level inline error",
    );
    if (!errBox?.textContent.includes("eva level turbo")) {
      issues.push("403 inline error missing eva level turbo command");
    }

    // Switch back to Ask on writes and launch -> navigates to live session
    launchDlg?.querySelector('[data-trust="ask"]')?.click();
    const promptEl = launchDlg?.querySelector('#work-launch-prompt');
    if (promptEl) promptEl.value = "Inspect the signup form";
    launchDlg?.querySelector('[data-launcher-submit="true"]')?.click();
    await waitForState(
      () => window.location.hash.startsWith("#/work/s/ws_new") && document.querySelector('[data-work-screen="session"]'),
      "navigated to newly created session",
    );

    // 409 sandbox_unavailable shown plainly on quick-start Start button
    window.location.hash = "#/work";
    await waitForState(
      () => document.querySelector('[data-work-screen="hub"]') && document.querySelector('[data-work-start="p_demo"]'),
      "returned to hub",
    );
    await fetch("/api/preview/work/sandbox", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ available: false }),
    });
    document.querySelector('[data-work-start="p_demo"]')?.click();
    await waitForState(
      () => document.querySelector(".work-banner-slot")?.textContent.includes("Sandbox is not available"),
      "409 sandbox_unavailable plain banner",
    );
    await fetch("/api/preview/work/sandbox", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ available: true }),
    });

    // Project filter route #/work/p/p_demo
    window.location.hash = "#/work/p/p_demo";
    await waitForState(
      () =>
        document.querySelector('[data-work-screen="hub"]') &&
        document.querySelectorAll('.work-project-row').length === 1 &&
        document.querySelector('[data-project-id="p_demo"]'),
      "filtered hub route #/work/p/p_demo",
    );
    "##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work",
        "/work-hub-driver.js",
        driver_js,
        "work-hub-result",
        &[("1280,800", false), ("1280,800", true)],
    );
}

#[test]
fn work_live_session_stream_queue_question_and_approval_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    await waitForState(
      () =>
        document.querySelector('[data-work-screen="session"]') &&
        document.querySelector('.work-proof-card[data-proof-status="unproven"]') &&
        document.querySelector('.question-batch-card.is-choice') &&
        document.querySelector('.work-approval-card[data-approval-id="a_demo1"]'),
      "ws_demo1 live session loaded",
    );

    const h1Text = document.querySelector("#main-content h1")?.textContent.trim() || "";
    if (!h1Text.includes("signup form")) issues.push("unexpected session h1: " + h1Text);

    // Header chips & Sandbox badge
    const metaText = document.querySelector(".work-session-meta")?.textContent || "";
    for (const expected of ["demo-repo", "OMP", "default", "Ask on writes", "Sandboxed", "Needs you"]) {
      if (!metaText.includes(expected)) issues.push("session header missing: " + expected);
    }

    // Stream blocks: collapsible thinking, expandable tool calls, markdown, amber Unproven proof
    if (!document.querySelector("details.work-thinking")) issues.push("missing collapsible thinking block");
    if (document.querySelectorAll("details.work-tool").length < 2) issues.push("missing tool call blocks");
    if (!document.querySelector(".work-assistant-msg .md-body strong")) {
      issues.push("assistant markdown did not render <strong>");
    }
    const proofCard = document.querySelector('.work-proof-card[data-proof-status="unproven"]');
    const proofChip = proofCard?.querySelector(".chip");
    if (!proofChip || !proofChip.classList.contains("warn") || proofChip.classList.contains("ok")) {
      issues.push("Unproven proof chip must be amber (.warn) and never green (.ok)");
    }

    // Side pane: tasks & sandbox info
    const sideText = document.querySelector('[data-work-side="true"]')?.textContent || "";
    if (!sideText.includes("Add email and password checks")) issues.push("side pane missing todo item");
    if (!sideText.includes("bubblewrap")) issues.push("side pane missing sandbox backend info");

    // Composer idempotency: focus + text survives a theme toggle / re-render
    const composer = document.getElementById("work-composer-input");
    composer.focus();
    composer.value = "Check edge cases too";
    composer.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("theme-toggle")?.click();
    await new Promise((r) => setTimeout(r, 120));
    if (document.getElementById("work-composer-input")?.value !== "Check edge cases too") {
      issues.push("composer draft wiped on re-render");
    }

    // Queue chip add (Enter while running/needs_you) and remove ([x])
    composer.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    const queueChip = await waitForState(
      () => document.querySelector('.work-queue-chip'),
      "queued chip appeared after Enter",
    );
    if (!queueChip?.textContent.includes("Check edge cases too")) {
      issues.push("queued chip missing submitted text");
    }
    queueChip?.querySelector('[data-queue-remove="0"]')?.click();
    await waitForState(
      () => !document.querySelector('.work-queue-chip'),
      "queued chip removed via [x]",
    );

    // Keyboard question selection: pick option 2 with key "2" then submit with "Enter"
    const firstOpt = document.querySelector('.question-batch-card.is-choice input.question-option-input');
    if (!firstOpt) {
      issues.push("missing question choice radio input");
    } else {
      firstOpt.focus();
      firstOpt.dispatchEvent(new KeyboardEvent("keydown", { key: "2", bubbles: true, cancelable: true }));
      const secondOpt = document.querySelectorAll('.question-batch-card.is-choice input.question-option-input')[1];
      if (!secondOpt || !secondOpt.checked) issues.push("key '2' did not select second choice");
      secondOpt?.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      await waitForState(
        () => !document.querySelector('.question-batch-card[data-question-batch-id="q_demo1"]'),
        "question card resolved after keyboard submit",
      );
    }

    // Approval card: click Allow
    document.querySelector('[data-approval-action="allow"][data-approval-id="a_demo1"]')?.click();
    await waitForState(
      () => !document.querySelector('.work-approval-card[data-approval-id="a_demo1"]'),
      "approval card resolved after Allow",
    );

    // Live SSE milestone appears in timeline
    await waitForState(
      () => document.querySelector('[data-work-timeline="true"]')?.textContent.includes("Answered:"),
      "SSE delivered question_answered milestone",
    );

    // Interrupt via [Stop] button while running -> session becomes Idle
    document.querySelector('[data-composer-stop="true"]')?.click();
    await waitForState(
      () => document.querySelector(".work-session-meta")?.textContent.includes("Idle"),
      "session interrupted to Idle via Stop",
    );

    // Switch to ws_demo2 (claude, idle, steer disabled) & test irreversible approval confirm step via SSE
    window.location.hash = "#/work/s/ws_demo2";
    await waitForState(
      () =>
        document.querySelector('[data-work-screen="session"]') &&
        document.querySelector(".work-session-meta")?.textContent.includes("Claude Code"),
      "ws_demo2 loaded",
    );
    const steerBtn = document.querySelector('[data-composer-steer="true"]');
    if (!steerBtn || !steerBtn.disabled || !steerBtn.getAttribute("data-steer-disabled-reason")) {
      issues.push("Steer button should be disabled with a reason when capabilities.steer is false");
    }
    const c2 = document.getElementById("work-composer-input");
    c2.focus();
    c2.value = "git push --force origin main";
    c2.dispatchEvent(new Event("input", { bubbles: true }));
    c2.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));

    const irrevCard = await waitForState(
      () => document.querySelector('.work-approval-card[data-irreversible="true"]'),
      "irreversible approval delivered via live SSE",
    );
    irrevCard?.querySelector('[data-approval-action="allow"]')?.click();
    const confirmBox = await waitForState(
      () => document.querySelector('[data-approval-confirm-step]'),
      "irreversible approval explicit confirm step",
    );
    confirmBox?.querySelector('[data-approval-action="confirm-allow"]')?.click();
    await waitForState(
      () => !document.querySelector('.work-approval-card[data-irreversible="true"]'),
      "irreversible approval confirmed and cleared",
    );

    // End session
    document.querySelector('[data-session-end="true"]')?.click();
    await waitForState(
      () => document.querySelector(".work-session-meta")?.textContent.includes("Ended"),
      "session ended state",
    );
    "##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work/s/ws_demo1",
        "/work-session-driver.js",
        driver_js,
        "work-session-result",
        &[("1280,800", false)],
    );
}

#[test]
fn work_zero_horizontal_overflow_across_viewports_and_themes() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    const checkOverflow = (label) => {
      const overflow = document.documentElement.scrollWidth - document.documentElement.clientWidth;
      if (overflow > 1) {
        issues.push(label + " horizontal overflow: " + overflow + "px");
      }
    };

    // 1. Hub screen
    await waitForState(
      () =>
        document.querySelector('[data-work-screen="hub"]') &&
        document.querySelector('[data-project-id="p_demo"]'),
      "hub loaded for overflow check",
    );
    checkOverflow("hub");

    if (window.innerWidth < 720) {
      const startBtn = document.querySelector('[data-work-start="p_demo"]');
      const rect = startBtn?.getBoundingClientRect();
      if (!rect || rect.height < 43) {
        issues.push("mobile touch target too small: " + (rect ? rect.height : 0));
      }
    }

    // 2. Live session screen
    window.location.hash = "#/work/s/ws_demo1";
    await waitForState(
      () =>
        document.querySelector('[data-work-screen="session"]') &&
        document.querySelector('.work-proof-card[data-proof-status="unproven"]'),
      "session loaded for overflow check",
    );
    checkOverflow("session");

    // On <1180px open collapsible drawer and verify zero overflow too
    if (window.innerWidth < 1180) {
      document.querySelector('[data-work-drawer-toggle="true"]')?.click();
      await waitForState(
        () => document.querySelector('.work-session-layout[data-drawer-open="true"]'),
        "side drawer opened",
      );
      checkOverflow("session-drawer-open");
    }
    "##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work",
        "/work-overflow-driver.js",
        driver_js,
        "work-overflow-result",
        &[
            ("320,640", false),
            ("320,640", true),
            ("375,667", false),
            ("375,667", true),
            ("1280,800", false),
            ("1280,800", true),
        ],
    );
}
