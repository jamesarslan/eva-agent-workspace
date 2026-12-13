#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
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
// 2. Preview API: the Work contract (status, tail and history, forms, resume, trust)
// ---------------------------------------------------------------------------

fn json_of(body: &str, what: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|err| panic!("{what} must be JSON ({err}): {body}"))
}

#[test]
fn preview_work_api_follows_the_work_contract() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    // Presets: harnesses, FreeHand connections, and the trust modes this computer allows.
    let (status, _, body) = http_get(addr, "/api/local/presets");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let presets = json_of(&body, "presets");
    assert_eq!(presets["sandbox"]["available"], true);
    assert_eq!(presets["sandbox"]["backend"], "bubblewrap");
    assert_eq!(presets["omp"]["presets"].as_array().unwrap().len(), 3);
    assert_eq!(presets["freehand"]["active_connection"], "vertex");
    assert!(presets["presets"].as_array().unwrap().iter().any(|p| p["harness"] == "claude"));
    let modes = presets["trust_modes"].as_array().expect("trust_modes");
    let ids: Vec<&str> = modes.iter().filter_map(|m| m["id"].as_str()).collect();
    assert_eq!(ids, ["strict", "ask", "experienced_engineer"]);
    assert!(modes.iter().all(|m| m["allowed"] == true), "Balanced allows every trust mode: {modes:?}");
    assert!(modes.iter().all(|m| m["label"].is_string() && m["description"].is_string()));
    let labels: Vec<&str> = modes.iter().filter_map(|m| m["label"].as_str()).collect();
    assert_eq!(labels, ["Ask for everything", "Ask for changes", "Experienced engineer"]);

    // Hub: every status, newest first, needs-you items from the live session only.
    let (status, _, body) = http_get(addr, "/api/local/work-sessions");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let hub = json_of(&body, "hub");
    assert_eq!(hub["work_level"]["level"], "balanced");
    assert_eq!(hub["needs_you"].as_array().unwrap().len(), 2);
    assert!(hub["needs_you"].as_array().unwrap().iter().all(|n| n["session_id"] == "ws_demo1"));
    let approval_item = hub["needs_you"].as_array().unwrap().iter().find(|n| n["kind"] == "approval").unwrap();
    assert_eq!(approval_item["title"], "Run the release script and push the tag");
    let sessions = hub["sessions"].as_array().unwrap();
    let status_of = |id: &str| -> (String, bool, bool) {
        let s = sessions.iter().find(|s| s["id"] == id).unwrap_or_else(|| panic!("hub missing {id}"));
        (
            s["status"].as_str().unwrap_or("").to_string(),
            s["live"].as_bool().unwrap_or(false),
            s["resumable"].as_bool().unwrap_or(false),
        )
    };
    assert_eq!(status_of("ws_work1"), ("running".to_string(), true, false));
    assert_eq!(status_of("ws_demo1"), ("needs_you".to_string(), true, false));
    assert_eq!(status_of("ws_demo2"), ("idle".to_string(), true, false));
    assert_eq!(status_of("ws_int1"), ("interrupted".to_string(), false, true));
    assert_eq!(status_of("ws_fail1"), ("failed".to_string(), false, true));
    assert_eq!(status_of("ws_demo3"), ("ended".to_string(), false, false));
    let progress = &hub["progress"]["ws_work1"];
    assert_eq!(progress["done"], 2);
    assert_eq!(progress["total"], 3);
    assert_eq!(progress["current"], "Commit the fix");
    assert!(hub["progress"].get("ws_int1").is_none());
    let (status, _, body) = http_get(addr, "/api/local/work-sessions?activity=true");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let activity = json_of(&body, "work activity");
    assert_eq!(activity.as_object().unwrap().len(), 5);
    for key in ["sessions", "needs_you", "progress", "has_more"] {
        assert_eq!(activity[key], hub[key], "{key}");
    }
    assert_eq!(activity["has_more"], false);
    assert!(activity.get("projects").is_none());
    let updated: Vec<&str> = sessions.iter().filter_map(|s| s["updated_at"].as_str()).collect();
    let mut sorted = updated.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(updated, sorted, "hub sessions must be newest first");
    let projects = hub["projects"].as_array().unwrap();
    for id in ["p_notes", "p_api"] {
        assert!(projects.iter().any(|p| p["id"] == id), "hub missing project {id}");
    }
    let failed = sessions.iter().find(|s| s["id"] == "ws_fail1").unwrap();
    assert!(failed["last_error"].as_str().unwrap_or("").contains("401 Unauthorized"));

    // Needs-you session: form question with fields, approval with command, summary and reason.
    let (status, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo1");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let detail = json_of(&body, "ws_demo1 detail");
    assert_eq!(detail["session"]["sandbox_enabled"], true);
    let q = &detail["pending_questions"][0];
    assert_eq!(q["request_id"], "q_demo1");
    assert!(!q["text"].as_str().unwrap_or("").is_empty());
    let kinds: Vec<&str> = q["fields"].as_array().unwrap().iter().filter_map(|f| f["kind"].as_str()).collect();
    assert_eq!(kinds, ["text", "url", "radio", "select", "checkbox", "textarea"]);
    let a = &detail["pending_approvals"][0];
    assert_eq!(a["summary"], "Run the release script and push the tag");
    assert!(a["command"].as_str().unwrap().lines().count() >= 7);
    assert!(a["reason"].as_str().unwrap().contains("Ask for changes"));
    assert_eq!(detail["todos"].as_array().unwrap().len(), 3);
    let evs = detail["events"].as_array().unwrap();
    assert!(evs.iter().any(|e| e["kind"] == "proof" && e["payload"]["status"] == "unproven"));
    assert!(evs.iter().any(|e| e["kind"] == "thinking_text"));
    assert!(evs.iter().any(|e| e["kind"] == "assistant_text"));
    assert!(evs.iter().any(|e| e["kind"] == "session_status" && e["payload"]["status"] == "needs_you"));
    assert!(!evs.iter().any(|e| e["kind"] == "text_delta"), "finished turns keep no delta rows");
    assert_eq!(detail["events_has_more_before"], false);
    assert_eq!(detail["events_last_seq"], evs.last().unwrap()["seq"]);

    let (status, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo1?after=5");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let after_detail = json_of(&body, "after detail");
    assert!(after_detail["events"].as_array().unwrap().iter().all(|e| e["seq"].as_i64().unwrap_or(0) > 5));

    // Long ended session: the tail first, then pages of history.
    let (status, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo3?tail=50");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let tail = json_of(&body, "ws_demo3 tail");
    let tail_events = tail["events"].as_array().unwrap();
    assert_eq!(tail_events.len(), 50);
    assert_eq!(tail["events_has_more_before"], true);
    let first_seq = tail["events_first_seq"].as_i64().unwrap();
    assert_eq!(tail_events[0]["seq"].as_i64().unwrap(), first_seq);
    assert_eq!(tail["session"]["live"], false);
    let (status, _, body) = http_get(
        addr,
        &format!("/api/local/work-sessions/ws_demo3/history?before={first_seq}&limit=100"),
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let page = json_of(&body, "history page");
    let page_events = page["events"].as_array().unwrap();
    assert_eq!(page_events.len(), 100);
    assert_eq!(page["has_more_before"], true);
    let seqs: Vec<i64> = page_events.iter().map(|e| e["seq"].as_i64().unwrap()).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "history must be ascending");
    assert!(seqs.iter().all(|s| *s < first_seq));
    let (_, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo3/history?before=5&limit=100");
    let first_page = json_of(&body, "first history page");
    assert_eq!(first_page["has_more_before"], false);
    assert_eq!(first_page["events"].as_array().unwrap().len(), 4);
    let (status, _, _) = http_get(addr, "/api/local/work-sessions/no_such_id");
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    // A non-live session's event stream replays and closes.
    let (status, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo3/events?after=630");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(body.contains("event: session_status"), "replay should include the ended status: {body}");

    // Trust and safety level: Experienced Engineer works at Balanced, Safe allows only Strict.
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_notes","harness":"omp","trust_mode":"experienced_engineer"}"#,
    );
    assert_eq!(status, "HTTP/1.1 201 Created", "{body}");
    assert_eq!(json_of(&body, "EE create")["session"]["trust_mode"], "experienced_engineer");
    let (status, _, body) = http_request(addr, "PUT", "/api/local/work-level", Some(r#"{"level":"safe"}"#));
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let (_, _, body) = http_get(addr, "/api/local/presets");
    let safe_modes = json_of(&body, "safe presets")["trust_modes"].clone();
    let ee = safe_modes.as_array().unwrap().iter().find(|m| m["id"] == "experienced_engineer").unwrap().clone();
    assert_eq!(ee["allowed"], false);
    assert!(ee["reason"].as_str().unwrap_or("").contains("eva level balanced"));
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_notes","harness":"omp","trust_mode":"experienced_engineer"}"#,
    );
    assert_eq!(status, "HTTP/1.1 403 Forbidden");
    let err403 = json_of(&body, "403");
    assert_eq!(err403["code"], "above_work_level");
    assert_eq!(err403["command"], "eva level balanced");
    let (status, _, body) = http_post(addr, "/api/local/work-sessions", r#"{"project_id":"p_notes"}"#);
    assert_eq!(status, "HTTP/1.1 201 Created", "{body}");
    assert_eq!(json_of(&body, "safe default")["session"]["trust_mode"], "strict", "Safe defaults to Strict");
    let (status, _, _) = http_post(addr, "/api/preview/work-level", r#"{"level":"balanced"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");

    // Bad requests, missing project, sandbox not available.
    let (status, _, _) = http_post(addr, "/api/local/work-sessions", r#"{}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let (status, _, _) = http_post(addr, "/api/local/work-sessions", r#"{"project_id":"p_missing"}"#);
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    let (status, _, _) = http_post(addr, "/api/local/work-sessions", r#"{"project_id":"p_api","harness":"unknown"}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    http_post(addr, "/api/preview/work/sandbox", r#"{"available":false}"#);
    let (status, _, body) = http_post(addr, "/api/local/work-sessions", r#"{"project_id":"p_api"}"#);
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    assert_eq!(json_of(&body, "409")["code"], "sandbox_unavailable");
    http_post(addr, "/api/preview/work/sandbox", r#"{"available":true}"#);
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_api","harness":"omp","preset":"fast","trust_mode":"ask","advisor":true,"worktree":true,"prompt":"Check the docs"}"#,
    );
    assert_eq!(status, "HTTP/1.1 201 Created");
    let created = json_of(&body, "201");
    assert_eq!(created["session"]["preset"], "fast");
    assert_eq!(created["session"]["worktree"], true);
    assert_eq!(created["session"]["title"], "Check the docs");
    assert!(created["web_url"].as_str().unwrap().starts_with("/app/#/work/s/"));

    // Input: queue, deduplicate, steer, steer not supported, remove from the queue.
    let (status, _, _) = http_post(addr, "/api/local/work-sessions/ws_demo1/input", r#"{"mode":"queue","message":"  "}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let q1_body = r#"{"mode":"queue","message":"Run lint too","submission_id":"sub-q1"}"#;
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_demo1/input", q1_body);
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(json_of(&body, "q1")["queue"].as_array().unwrap().len(), 1);
    let (_, _, body) = http_post(addr, "/api/local/work-sessions/ws_demo1/input", q1_body);
    assert_eq!(json_of(&body, "q1 again")["deduplicated"], true);
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/input",
        r#"{"mode":"steer","message":"Check the changelog first"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(json_of(&body, "steer")["queue"].as_array().unwrap().len(), 2);
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo2/input",
        r#"{"mode":"steer","message":"Change direction"}"#,
    );
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    assert_eq!(json_of(&body, "steer err")["code"], "steer_unsupported");
    let (status, _, body) = http_delete(addr, "/api/local/work-sessions/ws_demo1/queue/0");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(json_of(&body, "removed")["queue"].as_array().unwrap().len(), 1);
    let (status, _, _) = http_delete(addr, "/api/local/work-sessions/ws_demo1/queue/99");
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    let (status, _, _) = http_delete(addr, "/api/local/work-sessions/ws_demo1/queue/abc");
    assert_eq!(status, "HTTP/1.1 400 Bad Request");

    // Form answers: a required field must be filled; the answer is sent as `data`.
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/answer",
        r#"{"request_id":"q_demo1","data":{"branch":"","remote":"ssh://git@example.com/team/example-api.git","mode":"normal"}}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let missing = json_of(&body, "missing field");
    assert_eq!(missing["code"], "missing_field");
    assert!(missing["error"].as_str().unwrap().contains("Target branch"));
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/answer",
        r#"{"request_id":"q_demo1","data":{"branch":"main","remote":"example-api","mode":"normal"}}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let invalid = json_of(&body, "invalid answer");
    assert_eq!(invalid["code"], "invalid_answer");
    assert!(invalid["error"].as_str().unwrap().contains("Remote"), "{invalid}");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/answer",
        r#"{"request_id":"q_demo1","data":{"branch":"main","remote":"ssh://git@example.com/team/example-api.git","mode":"lease","reviewer":"","tags":true,"notes":""}}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/answer",
        r#"{"request_id":"q_demo1","answer":"Again"}"#,
    );
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    // Approvals.
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/decide",
        r#"{"request_id":"a_demo1","decision":"maybe"}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/decide",
        r#"{"request_id":"a_demo1","decision":"allow"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(json_of(&body, "decide")["session"]["status"], "running");
    let (status, _, _) = http_post(
        addr,
        "/api/local/work-sessions/ws_demo1/decide",
        r#"{"request_id":"a_demo1","decision":"deny"}"#,
    );
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_demo1/interrupt", "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(json_of(&body, "interrupt")["session"]["status"], "idle");

    // Resume: the interrupted session resumes; ended and live ones refuse.
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_int1/interrupt", "{}");
    assert_eq!(status, "HTTP/1.1 409 Conflict", "{body}");
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_int1/resume", "{}");
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let resumed = json_of(&body, "resume");
    assert_eq!(resumed["session"]["status"], "idle");
    assert_eq!(resumed["session"]["live"], true);
    assert_eq!(resumed["session"]["resumable"], false);
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_int1/resume", "{}");
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    assert_eq!(json_of(&body, "resume twice")["code"], "not_resumable");
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_demo3/resume", "{}");
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    assert_eq!(json_of(&body, "resume ended")["code"], "session_ended");
    let (_, _, body) = http_get(addr, "/api/local/work-sessions/ws_int1");
    let int_events = json_of(&body, "ws_int1 after resume")["events"].clone();
    let statuses: Vec<&str> = int_events
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "session_status")
        .filter_map(|e| e["payload"]["status"].as_str())
        .collect();
    assert!(statuses.ends_with(&["interrupted", "starting", "idle"]), "{statuses:?}");
    let notes: Vec<&str> = int_events
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["kind"] == "status")
        .filter_map(|e| e["payload"]["state"].as_str())
        .collect();
    for note in ["command_output", "handled_without_turn", "expired", "context_lost"] {
        assert!(notes.contains(&note), "ws_int1 should hold a {note} note: {notes:?}");
    }

    // A slash command the agent answers by itself: notes, and no turn.
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_int1/input",
        r#"{"mode":"send","message":"/model"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    assert_eq!(json_of(&body, "slash command")["session"]["status"], "idle");
    let (_, _, body) = http_get(addr, "/api/local/work-sessions/ws_int1?after=0");
    let last_two: Vec<String> = json_of(&body, "after slash")["events"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .take(2)
        .map(|e| e["payload"]["state"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(last_two, ["handled_without_turn", "command_output"]);

    // A message to a failed, resumable session resumes it first.
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions/ws_fail1/input",
        r#"{"mode":"send","message":"Try again with the other key"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let sent = json_of(&body, "send to failed");
    assert_eq!(sent["session"]["status"], "running");
    assert_eq!(sent["session"]["live"], true);
    assert!(sent["session"]["last_error"].is_null());

    // Live stream: replay, then live events while the session is live.
    let mut sse_stream = TcpStream::connect(addr).expect("connect SSE");
    sse_stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    sse_stream
        .write_all(
            b"GET /api/local/work-sessions/ws_demo2/events?after=1 HTTP/1.1\r\nHost: localhost\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n",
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
    let poster = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        let (st, _, _) = http_post(
            addr,
            "/api/local/work-sessions/ws_demo2/input",
            r#"{"mode":"send","message":"Ping from SSE test"}"#,
        );
        assert_eq!(st, "HTTP/1.1 200 OK");
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    let (mut saw_ping, mut saw_id, mut saw_live, mut turn_over) = (false, false, false, false);
    let mut streamed: Vec<Value> = Vec::new();
    while Instant::now() < deadline && !turn_over {
        let mut line = String::new();
        match sse_reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                saw_ping |= line.starts_with(": ping");
                saw_id |= line.starts_with("id: ");
                if let Some(data) = line.strip_prefix("data: ") {
                    let ev: Value = serde_json::from_str(data.trim()).expect("SSE data is JSON");
                    saw_live |= ev["payload"]["message"] == "Ping from SSE test";
                    turn_over |= saw_live && ev["kind"] == "session_status" && ev["payload"]["status"] == "idle";
                    streamed.push(ev);
                }
            }
        }
    }
    drop(sse_reader);
    poster.join().unwrap();
    assert!(saw_ping, "SSE stream should emit : ping");
    assert!(saw_id, "SSE stream should emit id: <seq> frames");
    assert!(saw_live, "SSE stream should deliver live events");
    assert!(turn_over, "SSE stream should deliver the idle status when the turn ends");
    let first_piece = streamed
        .iter()
        .find(|e| e["kind"] == "text_delta")
        .map(|e| e["seq"].as_i64().unwrap())
        .expect("the reply streams as text_delta pieces");
    assert!(
        !streamed.iter().any(|e| e["kind"] == "assistant_text" && e["seq"].as_i64() == Some(first_piece)),
        "a merged message is not sent over the stream"
    );
    let (_, _, body) = http_get(addr, "/api/local/work-sessions/ws_demo2");
    let after_turn = json_of(&body, "ws_demo2 after turn");
    let after_events = after_turn["events"].as_array().unwrap();
    assert!(
        !after_events.iter().any(|e| e["kind"] == "text_delta"),
        "a finished turn keeps no delta rows"
    );
    let merged = after_events
        .iter()
        .find(|e| e["seq"].as_i64() == Some(first_piece))
        .expect("the merged message keeps the first piece's seq");
    assert_eq!(merged["kind"], "assistant_text");
    assert_eq!(merged["payload"]["text"], "Got it. Working on: Ping from SSE test");

    // End, then input is refused; unsupported methods answer 405.
    let (status, _, body) = http_post(addr, "/api/local/work-sessions/ws_demo2/end", "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let ended = json_of(&body, "end");
    assert_eq!(ended["session"]["status"], "ended");
    assert_eq!(ended["session"]["live"], false);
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
// 3. Headless Chromium tests
// ---------------------------------------------------------------------------

const NO_RAW_SOURCE_CHECK: &str = r##"
    const noRawSource = (label) => {
      const text = document.getElementById("main-content")?.innerText || "";
      for (const bad of ['{"', "<form", "<label", "<input", "[notes.py#"]) {
        if (text.includes(bad)) issues.push(label + " shows raw source: " + bad);
      }
    };
    const textOf = (sel) => document.querySelector(sel)?.textContent || "";
"##;

#[test]
fn work_hub_projects_launcher_and_options_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = format!(
        "{NO_RAW_SOURCE_CHECK}{}",
        r##"
    await waitForState(
      () =>
        document.querySelector("#main-content h1")?.textContent.trim() === "Work" &&
        document.querySelector('[data-work-needs-strip="true"]') &&
        document.querySelector('[data-project-id="p_api"]'),
      "Work hub loaded",
    );
    noRawSource("hub");

    const lede = textOf(".work-lede");
    if (lede !== "Coding sessions that run in your projects, even when this page is closed.") {
      issues.push("hub lede: " + lede);
    }
    const primaryCount = document.querySelectorAll("#main-content .btn.primary").length;
    if (primaryCount > 1) issues.push("expected at most one primary button on the hub, found " + primaryCount);

    // One plain status line.
    const summary = textOf('[data-work-summary="true"]');
    for (const part of ["1 working", "1 needs you", "1 ready", "2 stopped"]) {
      if (!summary.includes(part)) issues.push("summary missing '" + part + "': " + summary);
    }

    // Needs-you strip.
    const needLinks = Array.from(document.querySelectorAll('[data-work-needs-strip="true"] a.work-needs-item'));
    if (needLinks.length !== 2) issues.push("expected 2 needs-you links, got " + needLinks.length);
    if (!needLinks.every((a) => a.getAttribute("href") === "#/work/s/ws_demo1")) {
      issues.push("needs-you links should open ws_demo1");
    }
    if (!textOf('[data-work-needs-strip="true"]').includes("Run the release script and push the tag")) {
      issues.push("needs-you strip should name the approval by its summary");
    }

    // Projects: grouped, newest activity first, sessions newest first inside.
    const cards = Array.from(document.querySelectorAll("[data-project-card]")).map((c) => c.dataset.projectCard);
    if (cards[0] !== "p_notes" || cards[1] !== "p_api") issues.push("project order: " + cards.join(","));
    const notesRows = Array.from(document.querySelectorAll('[data-project-card="p_notes"] .work-session-row'))
      .map((r) => r.dataset.sessionId);
    if (notesRows.join(",") !== "ws_work1,ws_demo2,ws_fail1,ws_demo3") {
      issues.push("notes-app session order: " + notesRows.join(","));
    }
    const apiRows = Array.from(document.querySelectorAll('[data-project-card="p_api"] .work-session-row'))
      .map((r) => r.dataset.sessionId);
    if (apiRows.join(",") !== "ws_demo1,ws_int1") issues.push("example-api session order: " + apiRows.join(","));
    for (const row of document.querySelectorAll(".work-session-row-title")) {
      if (row.textContent.length > 73) issues.push("session title not trimmed: " + row.textContent);
    }
    const workRow = document.querySelector('.work-session-row[data-session-id="ws_work1"]');
    if (!workRow?.textContent.includes("Working")) issues.push("ws_work1 row should say Working");
    if (!document.querySelector('.work-session-row[data-session-id="ws_int1"]')?.textContent.includes("Interrupted")) {
      issues.push("ws_int1 row should say Interrupted");
    }
    if (!document.querySelector('.work-session-row[data-session-id="ws_fail1"]')?.textContent.includes("Failed")) {
      issues.push("ws_fail1 row should say Failed");
    }
    if (!textOf('[data-project-card="p_demo"]').includes("No sessions yet.")) {
      issues.push("a project without sessions should say so");
    }

    // The preview reads the existing snapshot. Never launch, resume or act on a request here.
    const peek = document.querySelector(".work-inspection");
    const choosePreview = (id) => document.querySelector('[data-preview-session="' + id + '"]')?.click();
    const currentPreview = () => document.querySelector(".work-peek-open")?.getAttribute("href");
    if (peek?.hidden || currentPreview() !== "#/work/s/ws_work1" ||
        !peek?.textContent.includes("Commit the fix") || peek.querySelector("progress")?.value !== 2 ||
        peek.querySelector("progress")?.max !== 3) issues.push("running session task preview missing");
    choosePreview("ws_demo1");
    if (!peek?.textContent.includes("2 requests") || currentPreview() !== "#/work/s/ws_demo1" ||
        peek?.querySelector("button")) issues.push("requests need review in the original session");
    choosePreview("ws_int1");
    if (!peek?.textContent.includes("Open to resume") || currentPreview() !== "#/work/s/ws_int1" ||
        peek?.querySelector("progress")) issues.push("interrupted session reused an active task");
    const ended = document.querySelector('[data-history-for="p_notes"]');
    if (!ended || ended.parentElement.open) issues.push("ended history should begin folded");
    const expanded = new Promise((resolve) => ended?.parentElement.addEventListener("toggle", resolve, { once: true }));
    ended?.click();
    await expanded;
    choosePreview("ws_demo3");
    if (!peek?.textContent.includes("Read session") || currentPreview() !== "#/work/s/ws_demo3") {
      issues.push("ended sessions should be read-only");
    }
    ended?.click();
    await waitForState(() => currentPreview() === "#/work/s/ws_work1", "preview leaves closed history");
    choosePreview("ws_work1");
    if (!peek?.hidden || currentPreview()) issues.push("the current preview should close on a second click");
    choosePreview("ws_int1");
    if (window.location.hash !== "#/work") issues.push("preview navigated away from Work");

    // The timer only requests activity. A timestamp-only update must not reset focus or history.
    const { refreshWorkActivity } = await import("/ui/view-work.js");
    const realFetch = window.fetch;
    const mockData = await realFetch("/api/local/work-sessions?activity=true").then((response) => response.json());
    const changes = [];
    window.fetch = async (input, init) => {
      const url = new URL(input.url || input, window.location.href);
      if (url.pathname === "/api/local/presets" || url.pathname === "/api/local/work-sessions") {
        changes.push(url.search);
        if (url.search === "?activity=true") return Response.json(mockData);
      }
      return realFetch(input, init);
    };
    try {
      const before = document.querySelector('[data-preview-session="ws_int1"]');
      before?.focus();
      mockData.checked_at = "2026-12-08T10:45:10Z";
      refreshWorkActivity();
      refreshWorkActivity();
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      if (document.activeElement !== before || changes.join() !== "?activity=true") {
        issues.push("activity refresh reset focus or repeated a full request");
      }
      const row = mockData.sessions.find((s) => s.id === "ws_work1");
      row.queue_len = 2;
      mockData.progress.ws_work1.current = "Run the checks";
      refreshWorkActivity();
      await waitForState(() => textOf(".work-session-row").includes("2 queued"), "queue updated");
      if (document.activeElement?.dataset.previewSession !== "ws_int1" ||
          currentPreview() !== "#/work/s/ws_int1") issues.push("an update changed the selected session");
      choosePreview("ws_work1");
      if (!peek?.textContent.includes("Run the checks") || !peek?.textContent.includes("2 messages")) {
        issues.push("preview failed to update reported progress and queue");
      }
      if (changes.length !== 2 || changes.some((q) => q !== "?activity=true")) issues.push("unexpected activity calls");
    } finally { window.fetch = realFetch; }

    const apiRow = textOf('[data-project-id="p_api"]');
    for (const expected of ["Sandboxed", "release/1.4", "1 active session"]) {
      if (!apiRow.includes(expected)) issues.push("example-api row missing " + expected);
    }
    const notesRow = textOf('[data-project-id="p_notes"]');
    for (const expected of ["Host", "main", "uncommitted changes", "2 active sessions"]) {
      if (!notesRow.includes(expected)) issues.push("notes-app row missing " + expected);
    }

    // One session may have several pending requests. Session filters never
    // filter the requests out, and search composes with the status choice.
    const working = document.querySelector('[data-work-filter="working"]');
    const lookup = document.querySelector(".work-find");
    const compact = document.querySelector(".work-status-select");
    const shownIds = () => Array.from(document.querySelectorAll(".work-session-row"))
      .map((row) => row.dataset.sessionId).join(",");
    if (!working || !lookup || !compact) {
      issues.push("session filters or search missing");
    } else {
      working.click();
      if (currentPreview() !== "#/work/s/ws_work1") issues.push("preview did not follow the filter");
      if (shownIds() !== "ws_work1" || compact.value !== "working" || working.getAttribute("aria-pressed") !== "true") {
        issues.push("working filter should only show the running session");
      }
      if (document.querySelectorAll(".work-needs-item").length !== 2) {
        issues.push("the working filter hid a pending request");
      }
      lookup.value = "EXAMPLE-API";
      lookup.dispatchEvent(new Event("input"));
      if (currentPreview() || !peek.hidden) issues.push("empty search left the old session preview visible");
      if (shownIds() || !textOf(".work-groups-slot").includes("Clear filters")) {
        issues.push("no matches should offer to clear the filters");
      }
      compact.value = "waiting";
      compact.dispatchEvent(new Event("change"));
      if (shownIds() !== "ws_demo1" || working.getAttribute("aria-pressed") !== "false") {
        issues.push("compact status filter or project search did not work");
      }
      compact.value = "all";
      compact.dispatchEvent(new Event("change"));
      lookup.value = "Claude Code";
      lookup.dispatchEvent(new Event("input"));
      if (!shownIds().split(",").includes("ws_demo2")) issues.push("search did not match agent");
      lookup.value = "no matching project here";
      lookup.dispatchEvent(new Event("input"));
      document.querySelector(".work-groups-slot button")?.click();
      if (lookup.value || compact.value !== "all" || document.activeElement !== lookup || !shownIds().includes("ws_work1")) {
        issues.push("clearing filters did not restore the session list and search focus");
      }
    }

    // Project options: the sandbox switch says what it does.
    document.querySelector('[data-project-options="p_web"]')?.click();
    const optDlg = await waitForState(
      () => document.querySelector('dialog[data-work-dialog="project-options"][open]'),
      "project options dialog",
    );
    const optText = optDlg?.textContent || "";
    if (!optText.includes("Run Work sessions for this project in a sandbox")) {
      issues.push("project options missing the sandbox label");
    }
    if (!optText.includes("Agents can then change files only in this project folder and cannot see your SSH keys or other projects. Off by default.")) {
      issues.push("project options missing the sandbox explanation");
    }
    if (!optText.includes("Bubblewrap")) issues.push("project options missing the Bubblewrap backend");
    optDlg?.querySelector('[data-sandbox-value="on"]')?.click();
    await waitForState(
      () => document.querySelector('[data-project-id="p_web"]')?.textContent.includes("Sandboxed"),
      "web-app badge updated to Sandboxed",
    );
    optDlg?.querySelector('[data-sandbox-value="off"]')?.click();
    await waitForState(
      () => document.querySelector('[data-project-id="p_web"]')?.textContent.includes("Host"),
      "web-app badge back to Host",
    );
    optDlg?.close();

    // Launcher: trust modes from the server, the project's saved trust as default, preset line.
    document.querySelector('[data-work-launcher="p_notes"]')?.click();
    const launchDlg = await waitForState(
      () => document.querySelector('dialog[data-work-dialog="launcher"][open]'),
      "launcher dialog",
    );
    const trustInputs = () => Array.from(launchDlg.querySelectorAll('input[name="work-launch-trust"]'));
    if (trustInputs().map((i) => i.value).join(",") !== "strict,ask,experienced_engineer") {
      issues.push("trust options: " + trustInputs().map((i) => i.value).join(","));
    }
    if (!trustInputs().every((i) => !i.disabled)) issues.push("every trust mode is allowed at Balanced");
    const checkedTrust = trustInputs().find((i) => i.checked)?.value;
    if (checkedTrust !== "experienced_engineer") issues.push("default trust should be the saved one, got " + checkedTrust);
    if (!textOf("#work-launch-preset-uses").includes("anthropic/claude-sonnet-4")) {
      issues.push("preset line should say what the preset uses: " + textOf("#work-launch-preset-uses"));
    }
    if (launchDlg.querySelector("[data-work-ceiling-hint]")) issues.push("the old ceiling hint should be gone");
    // The saved OMP preset wins above. Switching to Eva must pick its active
    // connection, even with no previous Eva sessions and the auto preset first.
    launchDlg.querySelector('[data-harness="eva"]')?.click();
    if (launchDlg.querySelector("#work-launch-preset")?.value !== "lane:free" ||
        !textOf("#work-launch-preset-uses").includes("openrouter/free")) {
      issues.push("Eva Native should use its active connection");
    }
    const nativeHint = textOf("#work-harness-hint");
    if (!nativeHint.includes("direct provider") || !nativeHint.includes("no agent tools") ||
        !nativeHint.includes("command-line tool") || !nativeHint.includes("configured arguments and access") ||
        !launchDlg.querySelector('#work-harness-hint a[href="#/"]')) {
      issues.push("Eva Native should distinguish direct replies and automatic routing before choosing a preset");
    }
    const nativePreset = launchDlg.querySelector("#work-launch-preset");
    const chooseNative = (preset) => {
      nativePreset.value = preset;
      nativePreset.dispatchEvent(new Event("change", { bubbles: true }));
      if (nativePreset.value !== preset || trustInputs().find((i) => i.checked)?.value !== checkedTrust) {
        issues.push("selecting a native preset changed the selection or trust");
      }
    };
    chooseNative("local");
    if (!textOf("#work-launch-preset-uses").includes("Work trust") ||
        textOf("#work-launch-preset-uses").includes("Text replies only")) {
      issues.push("automatic routing should explain the limit of Work trust modes");
    }
    chooseNative("lane:free");
    if (!textOf("#work-launch-preset-uses").includes("Text replies only") ||
        !textOf("#work-launch-preset-uses").includes("openrouter/free")) {
      issues.push("a pinned provider should explain direct replies");
    }
    launchDlg.querySelector('[data-harness="freehand"]')?.click();
    await waitForState(
      () => {
        const opts = Array.from(launchDlg.querySelectorAll("#work-launch-preset option")).map((o) => o.textContent);
        return opts.some((t) => t.includes("Vertex AI")) && opts.some((t) => t.includes("ChatGPT"));
      },
      "FreeHand presets",
    );
    launchDlg.querySelector('[data-harness="omp"]')?.click();
    await waitForState(
      () => launchDlg.querySelector('.work-launcher-warnings')?.textContent.includes("Higher blast radius"),
      "blast-radius warning for Experienced Engineer with the sandbox off",
    );

    // Sandbox not available: the launcher shows the error in plain words.
    const projSel = launchDlg.querySelector("#work-launch-project");
    projSel.value = "p_api";
    projSel.dispatchEvent(new Event("change", { bubbles: true }));
    await fetch("/api/preview/work/sandbox", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ available: false }),
    });
    launchDlg.querySelector('[data-launcher-submit="true"]')?.click();
    await waitForState(
      () => launchDlg.querySelector('[data-launcher-error="true"]')?.textContent.includes("sandbox"),
      "sandbox error inline in the launcher",
    );
    await fetch("/api/preview/work/sandbox", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ available: true }),
    });
    launchDlg.close();

    // Lower the safety level: only Strict stays selectable, the others say why.
    await fetch("/api/local/work-level", {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ level: "safe" }),
    });
    document.querySelector('[data-work-launcher="p_notes"]')?.click();
    const safeDlg = await waitForState(
      () => {
        const d = document.querySelector('dialog[data-work-dialog="launcher"][open]');
        const ee = d?.querySelector('[data-trust-option="experienced_engineer"]');
        return ee && ee.dataset.allowed === "false" ? d : null;
      },
      "launcher shows Safe-level trust modes",
    );
    const eeRow = safeDlg?.querySelector('[data-trust-option="experienced_engineer"]');
    if (!eeRow?.textContent.includes("eva level balanced")) issues.push("disabled trust mode should give its reason");
    if (!safeDlg?.querySelector('input[data-trust="experienced_engineer"]')?.disabled) {
      issues.push("Experienced Engineer must be disabled at Safe");
    }
    if (safeDlg?.querySelector('input[name="work-launch-trust"]:checked')?.value !== "strict") {
      issues.push("Safe should select Strict");
    }

    // Start with a prompt: the new session opens and the reply finishes live.
    safeDlg.querySelector("#work-launch-prompt").value = "Check the README for typos";
    safeDlg.querySelector('[data-launcher-submit="true"]')?.click();
    await waitForState(
      () => window.location.hash.startsWith("#/work/s/ws_new") && document.querySelector('[data-work-screen="session"]'),
      "opened the new session",
    );
    await waitForState(
      () =>
        document.querySelector('.work-assistant-msg[data-typing="false"]')?.textContent.includes("I am looking at the project now") &&
        document.querySelector(".work-status-pill")?.textContent.includes("Ready"),
      "scripted reply finished live",
    );
    const replies = Array.from(document.querySelectorAll(".work-assistant-msg")).filter((m) => m.textContent.includes("I am looking at the project now"));
    if (replies.length !== 1) issues.push("the finished reply should show once, got " + replies.length);
    if (!textOf("#main-content h1").includes("Check the README for typos")) {
      issues.push("new session title should come from the prompt: " + textOf("#main-content h1"));
    }
    await fetch("/api/preview/work-level", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ level: "balanced" }),
    });

    // Both kinds of saved native presets are clear before the next quick start.
    for (const [project_id, preset] of [["p_notes", "local"], ["p_web", "lane:free"]]) {
      await fetch("/api/local/work-sessions", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ project_id, harness: "eva", preset, trust_mode: "strict" }),
      });
    }
    window.location.hash = "#/work";
    await waitForState(
      () => document.querySelector('[data-work-start="p_api"]') &&
        document.querySelector('[data-work-start="p_notes"]')?.getAttribute("aria-label")?.includes("Eva Native"),
      "back on the hub with the updated profiles",
    );
    for (const [id, hint] of [["p_notes", "configured arguments and access"], ["p_web", "no agent tools"]]) {
      const start = document.querySelector('[data-work-start="' + id + '"]');
      if (!start?.getAttribute("aria-label")?.includes(hint) ||
          !start.closest(".work-project-row").innerText.includes(hint)) issues.push("missing saved preset hint for " + id);
    }
    // Quick start with the sandbox missing: a plain banner.
    await fetch("/api/preview/work/sandbox", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ available: false }),
    });
    document.querySelector('[data-work-start="p_api"]')?.click();
    await waitForState(
      () => document.querySelector(".work-banner-slot")?.textContent.includes("Sandbox is not available"),
      "sandbox banner after quick start",
    );
    await fetch("/api/preview/work/sandbox", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ available: true }),
    });

    // One project.
    window.location.hash = "#/work/p/p_notes";
    await waitForState(
      () =>
        document.querySelectorAll("[data-project-card]").length === 1 &&
        document.querySelector('[data-project-card="p_notes"]') &&
        document.querySelector("#main-content h1")?.textContent.trim() === "notes-app",
      "project route",
    );
    "##
    );

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work",
        "/work-hub-driver.js",
        &driver_js,
        "work-hub-result",
        &[("1280,800", false), ("1280,800", true)],
    );
}

#[test]
fn work_needs_you_session_approval_and_form_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = format!(
        "{NO_RAW_SOURCE_CHECK}{}",
        r##"
    await waitForState(
      () =>
        document.querySelector('[data-work-screen="session"]') &&
        document.querySelector('.work-proof-card[data-proof-status="unproven"]') &&
        document.querySelector('.work-question-card[data-question-id="q_demo1"]') &&
        document.querySelector('.work-approval-card[data-approval-id="a_demo1"]'),
      "ws_demo1 loaded",
    );
    noRawSource("needs-you session");

    if (!textOf("#main-content h1").includes("Get example-api ready for the 1.4 release")) {
      issues.push("session title: " + textOf("#main-content h1"));
    }
    const meta = textOf(".work-session-meta");
    for (const expected of ["Needs you", "example-api", "OMP", "default", "Ask for changes", "Sandboxed"]) {
      if (!meta.includes(expected)) issues.push("header missing: " + expected);
    }
    if (document.querySelector("[data-session-resume]")) issues.push("a live session has no Resume button");

    // Timeline in plain words.
    const timeline = textOf('[data-work-timeline="true"]');
    for (const expected of ["Read 2 files", "Ran", "python3 -m pytest -q", "Wrote scripts/release.sh", "All 24 tests pass."]) {
      if (!timeline.includes(expected)) issues.push("timeline missing: " + expected);
    }
    if (!document.querySelector("details.work-thinking")) issues.push("thinking should be a folded block");
    const proofChip = document.querySelector('.work-proof-card[data-proof-status="unproven"] .chip');
    if (!proofChip?.classList.contains("warn") || proofChip.classList.contains("ok")) {
      issues.push("Unproven proof chip must be amber");
    }

    // Approval: summary as headline, long command folded, quiet reason, three buttons.
    const card = document.querySelector('.work-approval-card[data-approval-id="a_demo1"]');
    if (card.querySelector(".work-card-title")?.textContent !== "Run the release script and push the tag") {
      issues.push("approval headline should be the summary");
    }
    const cmd = card.querySelector("[data-approval-command]");
    if (cmd?.dataset.collapsed !== "true" || cmd.textContent.includes("--follow-tags")) {
      issues.push("long command should start folded");
    }
    if (!card.querySelector(".work-approval-reason")?.textContent.includes("Ask for changes needs your OK")) {
      issues.push("approval reason missing");
    }
    const actions = Array.from(card.querySelectorAll("[data-approval-action]")).map((b) => b.textContent.trim());
    if (actions.join("|") !== "Approve|Approve for this session|Deny") issues.push("approval buttons: " + actions.join("|"));
    card.querySelector("[data-approval-show-all]")?.click();
    await waitForState(
      () => document.querySelector('[data-approval-command="a_demo1"]')?.textContent.includes("git push origin main --follow-tags"),
      "Show all unfolds the command",
    );

    // Form question: native controls from the fields, required marks, drafts, required check.
    const q = document.querySelector('.work-question-card[data-question-id="q_demo1"]');
    if (!q.textContent.includes("Push settings") || !q.textContent.includes("Where should the release go?")) {
      issues.push("question title or text missing");
    }
    const field = (name) => q.querySelector('[data-field-name="' + name + '"]');
    if (field("branch")?.querySelector("input")?.value !== "main") issues.push("branch should start as main");
    if (field("remote")?.querySelector("input")?.type !== "url") issues.push("remote should be a url input");
    if (!field("mode")?.querySelector('input[type="radio"][value="normal"]')?.checked) issues.push("radio default");
    if (!field("reviewer")?.querySelector("select")) issues.push("reviewer should be a select");
    if (!field("tags")?.querySelector('input[type="checkbox"]')?.checked) issues.push("checkbox default");
    if (!field("notes")?.querySelector("textarea")) issues.push("notes should be a textarea");
    const requiredMarks = q.querySelectorAll(".work-q-required").length;
    if (requiredMarks !== 3) issues.push("expected 3 required marks, got " + requiredMarks);

    const branch = field("branch").querySelector("input");
    branch.value = "";
    branch.dispatchEvent(new Event("input", { bubbles: true }));
    q.querySelector('[data-question-submit="q_demo1"]').click();
    await waitForState(
      () => document.querySelector('.work-question-card[data-question-id="q_demo1"]')?.textContent.includes("Fill in “Target branch” first."),
      "required field message",
    );
    const branchAgain = document.querySelector('.work-question-card [data-field-name="branch"] input');
    branchAgain.value = "release/1.4";
    branchAgain.dispatchEvent(new Event("input", { bubbles: true }));
    const remote = document.querySelector('.work-question-card [data-field-name="remote"] input');
    remote.value = "example-api";
    remote.dispatchEvent(new Event("input", { bubbles: true }));
    document.querySelector('[data-question-submit="q_demo1"]').click();
    await waitForState(
      () => document.querySelector(".work-question-card .work-question-error")?.textContent.includes("needs a full address"),
      "server's invalid_answer sentence next to the form",
    );
    if (document.querySelector('.work-question-card [data-field-name="branch"] input')?.value !== "release/1.4") {
      issues.push("an invalid answer must keep what was typed");
    }
    const remoteAgain = document.querySelector('.work-question-card [data-field-name="remote"] input');
    remoteAgain.value = "ssh://git@example.com/team/example-api.git";
    remoteAgain.dispatchEvent(new Event("input", { bubbles: true }));
    const lease = document.querySelector('.work-question-card [data-field-name="mode"] input[value="lease"]');
    lease.checked = true;
    lease.dispatchEvent(new Event("change", { bubbles: true }));
    document.querySelector('[data-question-submit="q_demo1"]').click();
    await waitForState(
      () =>
        !document.querySelector('.work-question-card[data-question-id="q_demo1"]') &&
        document.querySelector('[data-work-timeline="true"]')?.textContent.includes("You answered the question."),
      "form answered",
    );

    // Composer while the agent is busy: Enter queues; the chip can be removed.
    const composer = document.getElementById("work-composer-input");
    composer.focus();
    composer.value = "Check edge cases too";
    composer.dispatchEvent(new Event("input", { bubbles: true }));
    composer.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    const chipEl = await waitForState(() => document.querySelector(".work-queue-chip"), "queued chip");
    if (!chipEl?.textContent.includes("Check edge cases too")) issues.push("queued chip text");
    chipEl?.querySelector('[data-queue-remove="0"]')?.click();
    await waitForState(() => !document.querySelector(".work-queue-chip"), "queued chip removed");

    // Approve from the keyboard: Enter on the focused card.
    const approval = document.querySelector('.work-approval-card[data-approval-id="a_demo1"]');
    approval.focus();
    approval.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await waitForState(
      () =>
        !document.querySelector('.work-approval-card[data-approval-id="a_demo1"]') &&
        document.querySelector('[data-work-timeline="true"]')?.textContent.includes("You approved: Run the release script and push the tag") &&
        document.querySelector(".work-status-pill")?.textContent.includes("Working"),
      "approved with Enter; status from session_status",
    );

    // Stop: status becomes Ready.
    document.querySelector('[data-composer-stop="true"]')?.click();
    await waitForState(
      () => document.querySelector(".work-status-pill")?.textContent.includes("Ready"),
      "stopped to Ready",
    );

    // Claude Code session: steering off with a reason; an irreversible step needs a second OK.
    window.location.hash = "#/work/s/ws_demo2";
    await waitForState(
      () => document.querySelector(".work-session-meta")?.textContent.includes("Claude Code"),
      "ws_demo2 loaded",
    );
    const c2 = document.getElementById("work-composer-input");
    c2.focus();
    c2.value = "git push --force origin main";
    c2.dispatchEvent(new Event("input", { bubbles: true }));
    c2.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    const irrev = await waitForState(
      () => document.querySelector('.work-approval-card[data-irreversible="true"]'),
      "irreversible approval arrives live",
    );
    if (!irrev?.textContent.includes("Force-push to the remote")) issues.push("irreversible headline");
    if (irrev?.querySelector('[data-approval-action="allow_session"]')) {
      issues.push("an irreversible step cannot be approved for the whole session");
    }
    const steerBtn = document.querySelector('[data-composer-steer="true"]');
    if (!steerBtn?.disabled || !steerBtn.getAttribute("data-steer-disabled-reason")) {
      issues.push("Steer must be disabled with a reason for Claude Code");
    }
    irrev?.querySelector('[data-approval-action="allow"]')?.click();
    const confirmBox = await waitForState(() => document.querySelector("[data-approval-confirm-step]"), "confirm step");
    confirmBox?.querySelector('[data-approval-action="confirm-allow"]')?.click();
    await waitForState(
      () => !document.querySelector('.work-approval-card[data-irreversible="true"]'),
      "irreversible approval confirmed",
    );

    document.querySelector('[data-session-end="true"]')?.click();
    await waitForState(
      () =>
        document.querySelector(".work-status-pill")?.textContent.includes("Ended") &&
        document.getElementById("work-composer-input")?.disabled,
      "session ended",
    );
    "##
    );

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work/s/ws_demo1",
        "/work-session-driver.js",
        &driver_js,
        "work-session-result",
        &[("1280,800", false)],
    );
}

#[test]
fn work_session_timeline_resume_and_history_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = format!(
        "{NO_RAW_SOURCE_CHECK}{}",
        r##"
    // 1. A working session: humane tool rows, the reply being typed, quiet auto approvals.
    await waitForState(
      () =>
        document.querySelector('[data-work-screen="session"]') &&
        document.querySelector('.work-assistant-msg[data-typing="true"]'),
      "ws_work1 loaded with a reply being typed",
    );
    noRawSource("working session");
    const pill = textOf(".work-status-pill");
    if (!pill.includes("Working")) issues.push("ws_work1 status: " + pill);
    const timeline = textOf('[data-work-timeline="true"]');
    for (const expected of [
      "Planned 3 tasks",
      "Read 3 files",
      "Edited notes.py",
      "Finished “Fix blank and empty notes in notes.py”",
      "Ran",
      "python3 test_notes.py",
      "Approved automatically: 1 file change and 1 command.",
      "All four tests pass now.",
    ]) {
      if (!timeline.includes(expected)) issues.push("working timeline missing: " + expected);
    }
    if (timeline.includes("auto-approved under Experienced Engineer policy")) {
      issues.push("auto approvals should be one quiet line, not raw status text");
    }
    const editRow = Array.from(document.querySelectorAll("details.work-tool")).find((d) => d.textContent.includes("Edited notes.py"));
    editRow?.querySelector("summary")?.click();
    await waitForState(() => editRow?.open, "edit row opens");
    const diff = editRow?.querySelector(".work-code-diff")?.textContent || "";
    if (!diff.includes("if text.strip():") || diff.includes("[notes.py#")) issues.push("edit row should show the change only: " + diff);
    if (document.querySelectorAll('[data-work-side="true"] .work-todo-phase').length) {
      issues.push("a single phase must not repeat as a heading");
    }
    const todoStates = Array.from(document.querySelectorAll(".work-todo-item")).map((i) => i.dataset.todoStatus);
    if (todoStates.join(",") !== "completed,completed,in_progress") issues.push("todo states: " + todoStates.join(","));
    if (!document.querySelector('[data-session-interrupt="true"]') || document.querySelector('[data-session-interrupt="true"]').hidden) {
      issues.push("Interrupt should show while the agent works");
    }
    document.querySelector('[data-session-interrupt="true"]')?.click();
    await waitForState(
      () =>
        document.querySelector(".work-status-pill")?.textContent.includes("Ready") &&
        document.querySelector('[data-work-timeline="true"]')?.textContent.includes("You stopped this turn.") &&
        document.querySelectorAll('.work-assistant-msg[data-typing="false"]').length > 0 &&
        !document.querySelector('.work-assistant-msg[data-typing="true"]'),
      "interrupted turn",
    );

    // 2. Interrupted: a banner with Resume; the expired approval is reported plainly.
    window.location.hash = "#/work/s/ws_int1";
    const intBanner = await waitForState(
      () => document.querySelector('[data-banner-kind="interrupted"]'),
      "interrupted banner",
    );
    if (!intBanner?.textContent.includes("Eva restarted while this session was open. Resume to continue where it left off.")) {
      issues.push("interrupted banner text: " + intBanner?.textContent);
    }
    if (!textOf('[data-work-timeline="true"]').includes("1 pending approval expired when Eva restarted.")) {
      issues.push("expired approvals should be reported");
    }
    const intTimeline = textOf('[data-work-timeline="true"]');
    if (!document.querySelector('.work-command-output[data-note="command_output"]')?.textContent.includes("Model: anthropic/claude-sonnet-4")) {
      issues.push("command output should show as a quiet note");
    }
    if (!intTimeline.includes("The agent handled this command without starting a turn.")) {
      issues.push("handled_without_turn should show as a quiet note");
    }
    if (document.querySelector(".work-approval-card")) issues.push("expired approvals must not show as cards");
    if (!textOf(".work-status-pill").includes("Interrupted")) issues.push("ws_int1 status pill");
    document.querySelector("[data-session-resume]")?.click();
    await waitForState(
      () =>
        !document.querySelector('[data-banner-kind="interrupted"]') &&
        document.querySelector(".work-status-pill")?.textContent.includes("Ready") &&
        document.querySelector('[data-work-timeline="true"]')?.textContent.includes("Resumed."),
      "resumed",
    );
    await waitForState(
      () => document.querySelector('.work-milestone[data-note="context_lost"]')?.textContent.includes("could not find its earlier conversation"),
      "context_lost note after resuming",
    );

    // 3. Failed: the reason, then a message resumes it ("Resuming…") and the reply arrives live.
    window.location.hash = "#/work/s/ws_fail1";
    const failBanner = await waitForState(() => document.querySelector('[data-banner-kind="failed"]'), "failed banner");
    if (!failBanner?.textContent.includes("401 Unauthorized")) issues.push("failed banner should give the reason");
    if (!failBanner?.querySelector("[data-session-resume]")) issues.push("a resumable failure offers Resume");
    const c3 = document.getElementById("work-composer-input");
    if (c3.disabled) issues.push("a resumable session keeps the composer open");
    c3.focus();
    c3.value = "Try again with the other key";
    c3.dispatchEvent(new Event("input", { bubbles: true }));
    c3.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
    await waitForState(
      () =>
        !document.querySelector('[data-banner-kind="failed"]') &&
        document.querySelector('.work-assistant-msg[data-typing="false"]') &&
        document.querySelector('[data-work-timeline="true"]')?.textContent.includes("Got it. Working on: Try again with the other key") &&
        document.querySelector(".work-status-pill")?.textContent.includes("Ready"),
      "message resumed the failed session and the reply finished",
    );

    // 4. A long ended session: the tail first, "Show earlier" pages back and keeps the place.
    window.location.hash = "#/work/s/ws_demo3";
    await waitForState(
      () =>
        document.querySelector('[data-work-show-earlier="true"]') &&
        document.querySelector(".work-status-pill")?.textContent.includes("Ended"),
      "long session tail loaded",
    );
    const firstUser = "Tidy up notes-app one file at a time. Start with notes.py";
    if (textOf('[data-work-timeline="true"]').includes(firstUser)) issues.push("the tail should not hold the first turn");
    if (!document.getElementById("work-composer-input")?.disabled) issues.push("an ended session has no composer");
    if (!document.querySelector('[data-session-end="true"]')?.hidden) issues.push("an ended session hides End session");
    // The reading place: the first user message on screen before each page loads.
    const userMsg = (text) =>
      Array.from(document.querySelectorAll('[data-work-timeline="true"] .work-user-msg')).find(
        (n) => n.querySelector(".work-user-text")?.textContent === text,
      );
    let clicks = 0;
    while (document.querySelector('[data-work-show-earlier="true"]') && clicks < 6) {
      const first = document.querySelector('[data-work-timeline="true"] .work-user-msg .work-user-text');
      const anchorText = first ? first.textContent : "";
      const before = first ? first.getBoundingClientRect().top : 0;
      const count = document.querySelectorAll('[data-work-timeline="true"] > *').length;
      document.querySelector('[data-work-show-earlier="true"]').click();
      await waitForState(
        () => document.querySelectorAll('[data-work-timeline="true"] > *').length > count,
        "earlier events loaded",
      );
      await new Promise((r) => requestAnimationFrame(() => r()));
      const again = anchorText ? userMsg(anchorText) : null;
      if (!again) {
        issues.push("the message the reader was at should still be there after Show earlier");
      } else {
        const moved = again.querySelector(".work-user-text").getBoundingClientRect().top - before;
        if (Math.abs(moved) > 48) issues.push("Show earlier should keep the reading place (moved " + Math.round(moved) + "px)");
      }
      clicks += 1;
    }
    if (clicks !== 2) issues.push("expected two pages of history, got " + clicks);
    if (!textOf('[data-work-timeline="true"]').includes(firstUser)) issues.push("all history should be loaded at the end");
    const opened = performance.getEntriesByType("resource").some((e) => e.name.includes("/ws_demo3/events"));
    if (opened) issues.push("an ended session must not open the live stream");
    "##
    );

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work/s/ws_work1",
        "/work-timeline-driver.js",
        &driver_js,
        "work-timeline-result",
        &[("1280,800", false)],
    );
}

#[test]
fn settings_freehand_plan_switch_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    await waitForState(
      () => document.querySelector('#settings-freehand-connections [data-freehand-connection="chatgpt"]'),
      "FreeHand connections in Settings",
    );
    const block = await waitForState(() => document.getElementById("settings-freehand-plan"), "FreeHand plan block");
    const active = block?.querySelector("[data-freehand-active-name]");
    if (active?.dataset.freehandActiveName !== "Vertex AI") issues.push("active connection name: " + active?.dataset.freehandActiveName);
    if (block?.querySelector("[data-freehand-chatgpt-plan]")) issues.push("Vertex AI is not a ChatGPT plan");
    const toggle = document.getElementById("settings-freehand-switch-on-limit");
    if (!toggle || toggle.checked) issues.push("switch should start off");
    if (!block?.textContent.includes("Switch to your ChatGPT plan when Gemini reaches its limit")) issues.push("switch label");
    if (!block?.textContent.includes("Sign in to ChatGPT in FreeHand to use this.")) issues.push("sign-in line");
    toggle?.click();
    let saved = false;
    for (let i = 0; i < 40 && !saved; i += 1) {
      const res = await fetch("/api/settings/harness").then((r) => r.json());
      saved = res.freehand && res.freehand.switch_on_limit === true;
      if (!saved) await new Promise((r) => setTimeout(r, 100));
    }
    if (!saved) issues.push("switch_on_limit was not saved");
    if (!document.getElementById("settings-freehand-switch-on-limit")?.checked) issues.push("switch should stay on");

    document.querySelector('[data-freehand-switch="chatgpt"]')?.click();
    await waitForState(
      () =>
        document.querySelector("#settings-freehand-plan [data-freehand-active-name]")?.dataset.freehandActiveName === "ChatGPT" &&
        document.querySelector("#settings-freehand-plan [data-freehand-chatgpt-plan]"),
      "ChatGPT plan label after switching",
    );
    if (!document.querySelector('[data-freehand-connection="chatgpt"]')?.textContent.includes("ChatGPT plan")) {
      issues.push("the ChatGPT connection row should say ChatGPT plan");
    }
    "##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/settings-freehand-driver.js",
        driver_js,
        "settings-freehand-result",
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
      if (overflow > 1) issues.push(label + " horizontal overflow: " + overflow + "px");
    };

    await waitForState(
      () => document.querySelector('[data-work-screen="hub"]') && document.querySelector('[data-project-id="p_api"]'),
      "hub loaded",
    );
    checkOverflow("hub");
    if (window.innerWidth < 720) {
      const preview = document.querySelector(".work-inspection");
      const button = document.querySelector('[data-preview-session="ws_work1"]');
      if (!preview?.hidden) issues.push("phone preview should start closed");
      button?.click();
      if (preview?.hidden || button?.closest(".work-session-line")?.nextElementSibling !== preview ||
          !preview?.textContent.includes("Commit the fix")) issues.push("phone preview missing below selected session");
      checkOverflow("phone preview");
      button?.click();
      if (!preview?.hidden || button?.getAttribute("aria-pressed") !== "false") issues.push("phone preview did not close");
      const rect = document.querySelector('[data-work-start="p_api"]')?.getBoundingClientRect();
      if (!rect || rect.height < 43) issues.push("mobile touch target too small: " + (rect ? rect.height : 0));
    }

    document.querySelector('[data-work-launcher="p_notes"]')?.click();
    await waitForState(() => document.querySelector('dialog[data-work-dialog="launcher"][open]'), "launcher open");
    checkOverflow("launcher");
    document.querySelector('[data-harness="eva"]')?.click();
    const nativePreset = document.querySelector("#work-launch-preset");
    nativePreset.value = "local";
    nativePreset.dispatchEvent(new Event("change"));
    const nativeHint = document.querySelector("#work-harness-hint");
    if (!nativeHint.innerText.includes("configured arguments and access") ||
        nativeHint.scrollWidth > nativeHint.clientWidth + 1) issues.push("native routing hint missing or clipped");
    checkOverflow("native launcher");
    document.querySelector('dialog[data-work-dialog="launcher"][open]')?.close();

    for (const id of ["ws_demo1", "ws_work1", "ws_int1"]) {
      window.location.hash = "#/work/s/" + id;
      await waitForState(
        () =>
          document.querySelector('[data-work-screen="session"]') &&
          document.querySelector(".work-status-pill") &&
          document.querySelector('[data-work-timeline="true"]')?.children.length > 2,
        id + " loaded",
      );
      checkOverflow(id);
      if (window.innerWidth < 1180) {
        document.querySelector('[data-work-drawer-toggle="true"]')?.click();
        await waitForState(() => document.querySelector('.work-session-layout[data-drawer-open="true"]'), "drawer open");
        checkOverflow(id + " with details open");
        document.querySelector('[data-work-drawer-toggle="true"]')?.click();
      }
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
            ("390,844", false),
            ("390,844", true),
            ("1280,800", false),
            ("1280,800", true),
        ],
    );
}
