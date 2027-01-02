#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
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
    CdpSession::launch_for_test(browser_bin).expect("launch headless CDP session").0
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
  return new Promise((resolve, reject) => {
    let settled = false;
    const done = (val) => {
      if (settled) return;
      settled = true;
      observer.disconnect();
      clearInterval(poll);
      clearTimeout(timer);
      if (val) resolve(val);
      else reject(new Error("timeout: " + label + " at " + location.hash));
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
    const timer = setTimeout(() => done(null), maxMs);
    check();
  });
}
"##;
    let box_kit = include_str!("fixtures/message-box-common.js");
    let full_driver = format!(
        "{wait_helper}\n{box_kit}\n(async () => {{\n  try {{\n{driver_js}\n  }} catch (err) {{\n    issues.push(\"exception: \" + String(err && err.stack ? err.stack : err));\n  }}\n  const out = document.createElement(\"div\");\n  out.id = \"{result_id}\";\n  out.hidden = true;\n  out.textContent = issues.length ? \"FAIL: \" + issues.join(\" | \") : \"PASS\";\n  document.body.append(out);\n}})();\n"
    );

    let mut session = launch_cdp_session(browser_bin);
    let result_expr = format!(r#"document.getElementById({result_id:?})?.textContent || """#);
    for &(viewport, dark) in viewports {
        let (w, h) = parse_viewport(viewport);
        let handle = PreviewServer::bind_with_scenario("127.0.0.1:0", scenario)
            .expect("bind loopback preview")
            .spawn_with_driver(driver_name, full_driver.clone());
        wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT)
            .expect("preview ready with browser driver");
        let url = format!("http://{}/{initial_hash}", handle.addr());
        let wait_res = session.open_and_wait(
            &url,
            w,
            h,
            dark,
            &result_expr,
            result_id,
            DEFAULT_STATE_WAIT_TIMEOUT,
        );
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
    assert_eq!(ids, ["strict", "ask", "edits", "experienced_engineer"]);
    assert!(
        modes.iter().all(|m| m["allowed"] == true),
        "Balanced allows strict, ask, and experienced_engineer: {modes:?}"
    );
    assert!(modes.iter().all(|m| m["label"].is_string() && m["description"].is_string()));
    let labels: Vec<&str> = modes.iter().filter_map(|m| m["label"].as_str()).collect();
    // "Allow everything" is no saved mode. It is switched on for one session at a time.
    assert_eq!(labels, ["Ask for everything", "Ask for changes", "Accept edits", "Smart"]);
    for agent in ["codex", "claude"] {
        let choices = presets["agent_access"][agent].as_array().expect("agent_access");
        let agent_ids: Vec<&str> = choices.iter().filter_map(|m| m["id"].as_str()).collect();
        assert_eq!(agent_ids, ["strict", "edits", "experienced_engineer"]);
        assert_eq!(choices[1]["label"], "Changes files in the project");
    }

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
    assert_eq!(activity.as_object().unwrap().len(), 6);
    assert_eq!(activity["left"]["ws_work1"]["left_count"], 1);
    for key in ["sessions", "needs_you", "progress", "left", "has_more"] {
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
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_notes","harness":"omp","trust_mode":"turbo"}"#,
    );
    assert_eq!(status, "HTTP/1.1 403 Forbidden", "{body}");
    let turbo403 = json_of(&body, "turbo 403 at balanced");
    assert_eq!(turbo403["code"], "above_work_level");
    assert_eq!(turbo403["command"], "eva level turbo --confirm turbo");
    let (status, _, _) = http_post(addr, "/api/preview/work-level", r#"{"level":"turbo"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (status, _, body) = http_post(
        addr,
        "/api/local/work-sessions",
        r#"{"project_id":"p_notes","harness":"omp","trust_mode":"turbo"}"#,
    );
    assert_eq!(status, "HTTP/1.1 201 Created", "{body}");
    assert_eq!(json_of(&body, "turbo create")["session"]["trust_mode"], "turbo");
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
    assert_eq!(status, "HTTP/1.1 404 Not Found");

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
    if (!textOf('[data-project-card="p_demo"]').includes("No sessions yet")) {
      issues.push("a project without sessions should say so");
    }

    // The preview reads the existing snapshot. Never launch, resume or act on a request here.
    const peek = document.querySelector(".work-inspection");
    const choosePreview = (id) => document.querySelector('[data-preview-session="' + id + '"]')?.click();
    const currentPreview = () => document.querySelector(".work-peek-open")?.getAttribute("href");
    if (peek?.hidden || currentPreview() !== "#/work/s/ws_work1" ||
        !peek?.textContent.includes("Commit the fix") || peek.querySelector("progress")?.value !== 2 ||
        peek.querySelector("progress")?.max !== 3) issues.push("running session task preview missing");
    if (peek?.querySelector(".work-peek-watch")?.getAttribute("href") !== "#/work/p/p_notes?watch=ws_work1") {
      issues.push("live stats must follow the exact Work session");
    }
    choosePreview("ws_demo1");
    if (!peek?.textContent.includes("2 requests") || currentPreview() !== "#/work/s/ws_demo1" ||
        [...(peek?.querySelectorAll("button") || [])].some((b) => b.textContent !== "Rename")) {
      issues.push("requests need review in the original session");
    }
    choosePreview("ws_int1");
    if (peek?.querySelector(".work-peek-watch")) issues.push("interrupted session offered live stats");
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
    for (const expected of ["No sandbox", "main", "uncommitted changes", "2 active sessions"]) {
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
    const memory = optDlg?.querySelector('[data-work-memory="p_web"]');
    const memoryLabel = () => document.querySelector('[data-project-id="p_web"] .work-memory-enabled');
    if (!memory || memory.disabled || memory.checked || memoryLabel()) {
      issues.push("folder memory should be available and off for web-app");
    } else {
      memory.click();
      await waitForState(() => !memory.disabled && memory.checked && memoryLabel(), "web-app memory enabled");
      if (document.querySelector('[data-project-id="p_notes"] .work-memory-enabled')) {
        issues.push("enabling web-app memory also enabled the notes folder");
      }
      memory.click();
      await waitForState(() => !memory.disabled && !memory.checked && !memoryLabel(), "web-app memory disabled");
    }
    optDlg?.querySelector('[data-sandbox-value="on"]')?.click();
    await waitForState(
      () => document.querySelector('[data-project-id="p_web"]')?.textContent.includes("Sandboxed"),
      "web-app badge updated to Sandboxed",
    );
    optDlg?.querySelector('[data-sandbox-value="off"]')?.click();
    await waitForState(
      () => document.querySelector('[data-project-id="p_web"]')?.textContent.includes("No sandbox"),
      "web-app badge back to No sandbox",
    );
    optDlg?.close();

    // Launcher: trust modes from the server, the project's saved trust as default, preset line.
    document.querySelector('[data-work-launcher="p_notes"]')?.click();
    const launchDlg = await waitForState(
      () => document.querySelector('dialog[data-work-dialog="launcher"][open]'),
      "launcher dialog",
    );
    await waitForState(() => launchDlg.querySelector('[data-launcher-submit][aria-busy="false"]'),
      "launcher checked the model and permissions");
    const trustInputs = () => Array.from(launchDlg.querySelectorAll('input[name="work-launch-trust"]'));
    if (textOf("#work-launch-level") !== "Level: Balanced") issues.push("launcher misreported the Balanced level");
    if (trustInputs().map((i) => i.value).join(",") !== "strict,ask,edits,experienced_engineer") {
      issues.push("trust options: " + trustInputs().map((i) => i.value).join(","));
    }
    if (!trustInputs().every((i) => !i.disabled)) {
      issues.push("Balanced allows every mode");
    }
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
        return opts.length === 1 && opts[0] === "FreeHand default" &&
          textOf("#work-launch-preset-uses").includes("FreeHand chooses the model");
      },
      "FreeHand default without unsupported host connection choices",
    );
    if (trustInputs().some(i => i.checked) || !launchDlg.querySelector("[data-launcher-submit]").disabled) {
      issues.push("Smart silently switched to FreeHand’s own settings");
    }
    launchDlg.querySelector('[data-harness="omp"]')?.click();
    launchDlg.querySelector("#work-trust-experienced_engineer").click();
    await waitForState(
      () => launchDlg.querySelector('.work-launcher-warnings')?.textContent.includes("Project sandbox off"),
      "sandbox warning for Experienced Engineer",
    );
    if (!textOf("#work-harness-hint").includes("reads doesn’t grant write access")) {
      issues.push("OMP should distinguish session read and write grants");
    }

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

    // A local change to Turbo should show on reopening without reloading the hub.
    await fetch("/api/preview/work-level", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ level: "turbo" }),
    });
    document.querySelector('[data-work-launcher="p_notes"]')?.click();
    const turboDlg = await waitForState(
      () => textOf("#work-launch-level") === "Level: Turbo" &&
        document.querySelector('dialog[data-work-dialog="launcher"][open]'),
      "launcher shows the new Turbo level",
    );
    if (turboDlg.querySelector('input[data-trust]:disabled')) issues.push("Turbo unexpectedly locked trust modes");
    // The level of the computer adds no further choice: "Allow everything" is the same row at every level.
    if (Array.from(turboDlg.querySelectorAll("input[data-trust]")).map((i) => i.value).join() !== "strict,ask,edits,experienced_engineer" ||
        !turboDlg.querySelector("#work-launch-everything") || turboDlg.textContent.includes("Bypass")) {
      issues.push("the launcher offers other modes than the message box");
    }
    const levelBanner = document.querySelector("#work-level-banner");
    if (!levelBanner?.innerText.includes("This computer is in Turbo") || levelBanner.hidden) {
      issues.push("the Work launcher and the Turbo warning disagree");
    }
    turboDlg.close();
    levelBanner.querySelector('[data-hide-turbo="remember"]').click();
    if (!levelBanner.hidden || localStorage.getItem("eva.hideTurbo.home") !== "1") issues.push("Turbo dismissal was not saved");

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
    if (textOf("#work-launch-level") !== "Level: Safe") issues.push("launcher kept the old level after lowering");
    if (!levelBanner?.hidden) issues.push("stale Turbo warning after lowering");
    if (localStorage.getItem("eva.hideTurbo.home")) issues.push("Turbo dismissal survived a change of level");
    const access = safeDlg.querySelector(".work-access");
    if (!access || access.open || !access.querySelector("summary")?.innerText.includes("Ask for everything")) {
      issues.push("access should summarize the saved level before opening");
    }
    access?.querySelector("summary")?.click();
    if (!access?.open) issues.push("the Access control must reveal the full trust choices");
    if (safeDlg.textContent.split("eva level balanced").length !== 2 ||
        !safeDlg.querySelector("#work-trust-hint")?.innerText.includes("eva level balanced")) {
      issues.push("Safe should show the local command once for both disabled trust modes");
    }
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

    // A missing folder must not turn a folder-only switch into a global grant.
    window.fetch = async (input, init) => {
      const response = await realFetch(input, init);
      if (new URL(input.url || input, location.href).pathname !== "/api/local/work-sessions") return response;
      const data = await response.json();
      const notes = data.projects?.find(p => p.id === "p_notes");
      if (notes) notes.folder = " ";
      return Response.json(data);
    };
    window.location.hash = "#/work/p/p_notes";
    await waitForState(
      () =>
        document.querySelectorAll("[data-project-card]").length === 1 &&
        document.querySelector('[data-project-card="p_notes"]') &&
        document.querySelector("#main-content h1")?.textContent.trim() === "notes-app",
      "project route",
    );
    window.fetch = realFetch;
    document.querySelector('[data-project-options="p_notes"]').click();
    const options = await waitForState(() => document.querySelector('dialog[data-work-dialog="project-options"][open]'),
      "options for unavailable folder");
    if (options.querySelector("[data-work-memory]")) issues.push("folder memory offered without a path");
    options.close();
    // On POSIX a literal backslash is not the separator in /home/user/dev/web-app.
    await realFetch("/api/local/memory/scopes/bind", {
      method: "POST", headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ path: "/home/user/dev\\web-app", enabled: true }),
    });
    location.hash = "#/work";
    await waitForState(() => document.querySelector('[data-project-options="p_web"]'), "original web folder");
    if (memoryLabel()) issues.push("sibling path changed the folder memory indicator");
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
fn work_questions_keep_each_label_once_and_preserve_required_answers() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/work-question-driver.js",
        include_str!("fixtures/work-question.js"),
        "work-question-result",
        &[("320,640", false), ("390,844", true), ("1280,800", false)],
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
    for (const expected of ["example-api", "OMP", "default", "Sandboxed"]) {
      if (!meta.includes(expected)) issues.push("header missing: " + expected);
    }
    if (boxKit.text("work-access") !== "Ask for changes") issues.push("the message box names another access: " + boxKit.text("work-access"));
    if (!document.querySelector("[data-work-now]")?.hidden) issues.push("header should stay quiet while a waiting card is shown: " + textOf("[data-work-now]"));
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

    // Approval: summary as headline, command shown in full (never shortened), quiet reason, no session grant for git push.
    const card = document.querySelector('.work-approval-card[data-approval-id="a_demo1"]');
    if (card.querySelector(".work-card-title")?.textContent !== "Run the release script and push the tag") {
      issues.push("approval headline should be the summary");
    }
    const cmd = card.querySelector("[data-approval-command]");
    if (!cmd || !cmd.textContent.includes("git push origin main --follow-tags") || card.querySelector("[data-approval-show-all]")) {
      issues.push("command should be shown in full without folding");
    }
    if (!card.querySelector(".work-approval-reason")?.textContent.includes("Ask for changes needs your OK")) {
      issues.push("approval reason missing");
    }
    const actions = Array.from(card.querySelectorAll("[data-approval-action]")).map((b) => b.textContent.trim());
    if (actions.join("|") !== "Allow once|Deny") issues.push("approval buttons: " + actions.join("|"));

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
    if (!steerBtn?.disabled || !steerBtn.title.includes("Claude Code cannot change course")) {
      issues.push("Steer must be disabled with a reason for Claude Code");
    }
    irrev?.querySelector('[data-approval-action="allow"]')?.click();
    const confirmBox = await waitForState(() => document.querySelector("[data-approval-confirm-step]"), "confirm step");
    confirmBox?.querySelector('[data-approval-action="confirm-allow"]')?.click();
    await waitForState(
      () => !document.querySelector('.work-approval-card[data-irreversible="true"]'),
      "irreversible approval confirmed",
    );

    // Ending closes the conversation for good, so Eva asks first.
    document.querySelector('[data-session-end="true"]')?.click();
    const endDialog = await waitForState(() => document.querySelector('dialog[open][aria-label="End this session?"]'), "end question");
    if (document.querySelector(".work-status-pill")?.textContent.includes("Ended")) issues.push("ended without a question");
    Array.from(endDialog?.querySelectorAll("button") || []).find((b) => b.textContent === "End session")?.click();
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
      "All four tests pass now.",
    ]) {
      if (!timeline.includes(expected)) issues.push("working timeline missing: " + expected);
    }
    if (/approved automatically|auto-approved|you approved/i.test(timeline)) {
      issues.push("an answer or a mode left a line of its own in the conversation");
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
    const manyEdits = Array.from(document.querySelectorAll("details.work-tool")).find((d) => d.textContent.includes("Edited notes.py"));
    const everyChange = manyEdits?.querySelector(".work-code-diff")?.textContent || "";
    for (const line of ["- def f(x):", "+ def f(value):", "- return x", "+ return value"]) {
      if (!everyChange.includes(line)) issues.push("a step with several edits should show each: " + line + " in " + everyChange);
    }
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
fn work_button_reviews_only_the_chat_draft_and_never_moves_the_thread() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work",
        "/chat-work-handoff-driver.js",
        include_str!("fixtures/chat-work-handoff.js"),
        "chat-work-handoff-result",
        &[("320,640", true), ("390,844", false), ("1280,800", false)],
    );
}

#[test]
fn work_chat_routes_preserve_account_model_and_explicit_access() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    const { prepareWorkLaunch, routeFromChat } = await import("/ui/view-work.js");
    const q = sel => document.querySelector(sel);
    const expect = (ok, why) => { if (!ok) issues.push(why); };
    const report = await fetch("/api/preview/shared-model", {method:"POST", body:"{}"}).then(r => r.json());
    const shared = report.model_connections[0].id;
    const managed = "mc_" + "e".repeat(32);
    expect(routeFromChat("harness", "", report)?.sourceProfile.preset === "agent-default",
      "Agent default must exclude the Work model order's shared account");
    report.model_connections.push({...report.model_connections[0], id: managed, managed: true, shared: false});
    report.vendor_profiles = ["omp", "freehand", "codex", "claude"].map((agent, index) =>
      ({ agent, label: "Personal", id: "vp_" + String(index).repeat(32) }));
    for (const {agent, id} of report.vendor_profiles) {
      const target = routeFromChat(agent, id, report);
      expect(target?.harness === agent && target.model_connection === id && target.sourceProfile.model_connection === id &&
        target.sourceProfile.preset === "default" && target.sourceProfile.trust_mode === "strict", "vendor pin " + agent);
      expect(routeFromChat(agent, "", report)?.model_connection === "", "agent default " + agent);
    }
    for (const id of [shared, managed]) {
      for (const agent of ["omp", "freehand"]) {
        expect(routeFromChat(agent, id, report)?.model_connection === id, "API account " + agent);
      }
      const native = routeFromChat("harness", id, report);
      expect(native?.harness === "eva" && native.chatSource === "Eva Native" && native.model_connection === "" &&
        native.sourceProfile.preset === "lane:" + id.replace(/^shared:/, ""), "native model preset");
    }
    for (const [agent, account] of [["pi", shared], ["agy", ""], ["classic", ""], ["codex", shared],
        ["claude", report.vendor_profiles[0].id], ["omp", "missing"], ["harness", report.vendor_profiles[2].id]]) {
      expect(routeFromChat(agent, account, report) === null, "unsafe agent or account combination " + agent);
    }
    expect(!routeFromChat("harness", shared, {...report, model_connections: [...report.model_connections,
      report.model_connections[0]]}), "duplicate account id should not map");

    const real = window.fetch;
    const creates = [];
    const lane = {kind: "lane", selector: "lane:local-demo", model: "demo", ready: true, thinking_levels: ["high"]};
    report.catalog = [lane];
    const nativeLane = routeFromChat("harness", "", report, "ask", "lane:local-demo:high");
    expect(nativeLane?.sourceProfile.preset === lane.selector && nativeLane.sourceProfile.agent_model === "thinking:high", "lost the Native lane or effort");
    expect(!routeFromChat("harness", "", report, "ask", "lane:local-demo:low"), "unsupported effort accepted");
    let shadow = false, noStrict = false, legacy = false, changeLane = false;
    window.fetch = async (target, options = {}) => {
      const path = new URL(target.url || target, location.href).pathname;
      if (path === "/api/local/work-sessions" && options.method === "POST") {
        creates.push(JSON.parse(options.body));
        return Response.json({ error: "Synthetic refusal" }, { status: 409 });
      }
      const response = await real(target, options);
      if (path === "/api/local/work-sessions") {
        const hub = await response.json();
        const notes = hub.projects?.find(p => p.id === "p_notes");
        if (notes) notes.last_profile = {harness:"eva", preset:"lane:free", trust_mode:"experienced_engineer", worktree:false};
        return Response.json(hub);
      }
      if (path !== "/api/local/presets") return response;
      const data = await response.json();
      data.presets.push({ id: "eva:" + lane.selector, name: lane.selector, model: changeLane ? "different" : lane.model,
        harness: "eva", source: "eva_lane", ready: true, thinking_levels: lane.thinking_levels });
      if (noStrict) data.trust_modes = data.trust_modes.filter(m => m.id !== "strict");
      if (legacy) data.presets = data.presets.filter(p => p.id !== "eva:agent-default");
      if (shadow) {
        data.model_connections = [];
        // A local lane now has exactly the id of the vanished Chat provider.
        data.presets.find(p => p.name === "lane:studio-router").source = "eva_lane";
      }
      return Response.json(data);
    };
    const submit = () => q("[data-launcher-submit]");
    const preset = () => q("#work-launch-preset")?.value;
    const review = async id => {
      await waitForState(() => q("#chat-input"), "back in Chat");
      prepareWorkLaunch("p_notes", "Draft only", { ...routeFromChat("harness", id, report), fromChat: true });
      location.hash = "#/work?launch=review";
      await waitForState(() => q("dialog[open] #work-chat-review"), "review dialog");
    };
    await review(shared);
    await waitForState(() => submit() && !submit().disabled, "verified shared provider");
    expect(preset() === "lane:studio-router" && q('[data-trust="strict"]').checked &&
      !q("#work-launch-worktree").checked, "wrong account, permissions or checkout on handoff");
    q('[data-harness="omp"]').click();
    const connection = () => q("#work-launch-connection")?.value;
    expect(connection() === shared && preset() === "default" && !submit().disabled,
      "switching from Native to OMP lost the shared Chat account");
    q('[data-harness="codex"]').click();
    expect(connection() === shared && submit().disabled, "unsupported agent fell back to its own account");
    q('[data-harness="omp"]').click();
    expect(connection() === shared && !submit().disabled && q("#work-launch-prompt").value === "Draft only",
      "lost the pinned model or draft on return to OMP");
    q('[data-harness="eva"]').click();
    expect(preset() === "lane:studio-router" && !connection() && !submit().disabled,
      "agent round trip lost the Chat model");
    shadow = true;
    submit().click();
    await waitForState(() => q("[data-launcher-error]")?.innerText.includes("Could not verify"), "model recheck");
    expect(submit().disabled && !creates.length && preset() === "lane:studio-router" &&
      q("#work-launch-prompt").value === "Draft only", "same-name local lane replaced Chat model");
    shadow = false;
    q("#work-launch-preset-uses button").click();
    await waitForState(() => !submit().disabled, "provider restored");
    submit().click();
    await waitForState(() => creates.length && !submit().disabled, "verified provider request");
    expect(creates[0].model_connection === "" && creates[0].preset === "lane:studio-router" &&
      creates[0].trust_mode === "strict", "wrong native route sent");
    q('dialog[open] a[href="#/"]').click();
    noStrict = true;
    await review("");
    await waitForState(() => !q('[data-trust="strict"]') && q('[data-trust="ask"]'), "daemon without strict");
    expect(preset() === "agent-default" && submit().disabled && q(".work-access").open &&
      !q("[data-trust]:checked"), "silent trust or model fallback");
    q('[data-trust="ask"]').click();
    await waitForState(() => !submit().disabled, "explicit access");
    legacy = true;
    submit().click();
    await waitForState(() => submit().disabled && q("#work-launch-preset-uses button"), "missing agent default");
    expect(creates.length === 1 && preset() === "agent-default", "older host switched to a shared account");
    legacy = false;
    q("#work-launch-preset-uses button").click();
    await waitForState(() => !submit().disabled, "verified agent default");
    submit().click();
    await waitForState(() => creates.length === 2, "explicit native order");
    expect(creates[1].preset === "agent-default" && creates[1].model_connection === "" &&
      creates[1].trust_mode === "ask", "agent default used the saved project profile");
    q('dialog[open] a[href="#/"]').click();
    await waitForState(() => q("#chat-input"), "back in Chat");
    prepareWorkLaunch("p_notes", "Direct model", { ...nativeLane, fromChat: true });
    location.hash = "#/work?launch=review";
    await waitForState(() => submit() && !submit().disabled, "lane ready");
    q('[data-harness="omp"]').click();
    q('[data-harness="eva"]').click();
    expect(preset() === lane.selector && !submit().disabled, "lost lane on agent switch");
    changeLane = true;
    submit().click();
    await waitForState(() => q("[data-launcher-error]")?.innerText.includes("Could not verify"), "lane model recheck");
    expect(submit().disabled && creates.length === 2, "changed model was submitted");
    changeLane = false;
    q("#work-launch-preset-uses button").click();
    await waitForState(() => !submit().disabled, "lane restored");
    submit().click();
    await waitForState(() => creates.length === 3, "direct lane");
    expect(creates[2].preset === lane.selector && creates[2].agent_model === "thinking:high", "lost lane or effort on submit");
    "##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/",
        "/work-chat-routes-driver.js",
        driver_js,
        "work-chat-routes-result",
        &[("320,640", false), ("1280,800", true)],
    );
}

#[test]
fn work_chat_review_pins_the_folder_and_rejects_missing_destinations() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    const q = sel => document.querySelector(sel);
    const { prepareWorkLaunch } = await import("/ui/view-work.js");
    const text = "Review the failing test without applying changes.";
    (await waitForState(() => q("#chat-input") && q("#nav-new"), "New chat")).click();
    const draft = await waitForState(() => q("#chat-input"), "Chat draft");
    draft.value = text;
    draft.dispatchEvent(new Event("input", { bubbles: true }));
    let creates = 0, started = 0;
    const send = window.fetch;
    window.fetch = (url, opts) => {
      if (opts?.method === "POST" && new URL(url, location.href).pathname === "/api/local/work-sessions") creates++;
      return send(url, opts);
    };
    const review = (project, extra) => {
      prepareWorkLaunch(project, text, Object.freeze({
        fromChat: true, harness: "omp", model_connection: "deleted-connection",
        onStarted: () => started++, ...extra,
      }));
      location.hash = "#/work?launch=review";
    };
    review("p_notes", { chatSource: "Pi", chatPlugins: true });
    const note = await waitForState(() => q("dialog[open] #work-chat-review"), "handoff note");
    const task = q("#work-launch-prompt");
    const project = q("#work-launch-project");
    if (task.value !== text || !project.disabled || project.value !== "p_notes" ||
        !project.parentElement.querySelector(".custom-select-trigger").disabled ||
        !note.innerText.includes("From Pi Chat") || !note.innerText.includes("Work will use OMP") ||
        !note.innerText.includes("Chat tools stay in Chat")) issues.push("missing pinned handoff context");
    if (!q("[data-launcher-submit]").disabled) issues.push("account review briefly allowed an unchecked launch");
    await waitForState(() => q('[data-launcher-submit][aria-busy="false"]'), "account verification");
    if (!task.isConnected || task.value !== text) issues.push("account review replaced the draft");
    if (!q("[data-launcher-submit]").disabled || q("#work-launch-connection")?.value !== "deleted-connection") {
      issues.push("an unavailable account must remain visible and block Start");
    }
    task.value = "Only in the Work editor";
    task.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, cancelable: true }));
    q('[data-harness="codex"]').click();
    if (!note.innerText.includes("Work will use Codex")) issues.push("agent change not reflected in review");
    const back = q('dialog[open] a[href="#/"]');
    if (back?.textContent !== "Back to Chat") issues.push("back link missing");
    back.click();
    await waitForState(() => location.hash === "#/" && q("#chat-input")?.value === text, "original unsent Chat draft");
    if (q("dialog[open]") || creates || started) issues.push("Back must leave Work without launching");
    review("", {});
    await waitForState(() => document.body.innerText.includes("Your draft is still in Chat"), "unavailable project guidance");
    if (q("#work-launch-prompt") || creates || started) issues.push("missing folder fell back to another project");
    "##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/",
        "/work-chat-review-driver.js",
        driver_js,
        "work-chat-review-result",
        &[("320,640", true), ("390,844", false), ("1280,800", false)],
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
      const links = Array.from(preview.querySelectorAll("a"));
      if (links.length !== 2 || links.some(a => {
        const r = a.getBoundingClientRect();
        return r.height < 44 || r.bottom > innerHeight + 1 ||
          !a.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
      }) || preview.scrollWidth > preview.clientWidth + 1) issues.push("phone preview links are clipped");
      checkOverflow("phone preview");
      button?.click();
      if (!preview?.hidden || button?.getAttribute("aria-pressed") !== "false") issues.push("phone preview did not close");
      const quick = await waitForState(() => document.querySelector('[data-work-start="p_api"]'),
        "quick start after loading the saved profile");
      const rect = quick?.getBoundingClientRect();
      if (!rect || rect.height < 43) issues.push("mobile touch target too small: " + (rect ? rect.height : 0));
    }

    document.querySelector('[data-work-launcher="p_notes"]')?.click();
    await waitForState(() => document.querySelector('dialog[data-work-dialog="launcher"][open]'), "launcher open");
    checkOverflow("launcher");
    const launchBody = document.querySelector("dialog[open] .dialog-body");
    const task = document.querySelector("#work-launch-prompt");
    if (!task || task.clientHeight < 100 || launchBody.scrollWidth > launchBody.clientWidth + 1) {
      issues.push("launcher needs room to edit without sideways scrolling");
    }
    await waitForState(() => document.querySelector('dialog[open] [data-launcher-submit][aria-busy="false"]'),
      "launcher finished checking models and access");
    checkOverflow("launcher with models and access");
    if (!task?.isConnected || launchBody.scrollWidth > launchBody.clientWidth + 1) {
      issues.push("loaded model controls replaced the editor or overflowed");
    }
    if (document.querySelector(".work-access")?.open || document.querySelector(".work-advanced")?.open) {
      issues.push("extra session settings should start collapsed");
    }
    const access = document.querySelector(".work-access > summary");
    access.click();
    await waitForState(() => {
      const option = document.querySelector(".work-trust-option").getBoundingClientRect();
      const body = launchBody.getBoundingClientRect();
      return option.top >= body.top - 1 && option.bottom <= body.bottom + 1;
    }, "expanded access options above the footer");
    access.click();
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
          // A question that waits stands in place of the state.
          document.querySelector(".work-status-pill, .work-approval-card") &&
          document.querySelector('[data-work-timeline="true"]')?.children.length > 2,
        id + " loaded",
      );
      checkOverflow(id);
      if (window.innerWidth < 1180) {
        const toggle = document.querySelector('[data-work-drawer-toggle="true"]');
        const details = document.getElementById(toggle?.getAttribute("aria-controls"));
        toggle?.click();
        await waitForState(() => document.querySelector('.work-session-layout[data-drawer-open="true"]'), "drawer open");
        if (!details || document.activeElement !== details) issues.push("Details did not focus the drawer");
        checkOverflow(id + " with details open");
        details?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
        if (document.activeElement !== toggle || toggle?.getAttribute("aria-expanded") !== "false") {
          issues.push("Escape should return focus to Details");
        }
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

#[test]
fn model_connections_manage_accounts_and_single_use_codes_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    location.hash = "#/models";
    const dialog = ".model-account-dialog[open]";
    const card = "#model-accounts";
    const credential = "#model-account-credential";
    const action = (name, container = card) =>
      Array.from(query(container).querySelectorAll("button")).find((b) => b.textContent === name);
    const submit = () => query(dialog + " [type=submit]").click();
    const closed = () => waitForState(() => !query(dialog) && !query(card)?.inert, "dialog settled");
    const verifyPrivate = () => {
      const shown = [document.body.innerText, location.href, JSON.stringify(localStorage), JSON.stringify(sessionStorage)].join(" ");
      expect(!/sample-key|sample-code|sample-error|one-request/.test(shown), "private input appeared outside the dialog");
    };
    await ready(card + " .model-account-row");
    expect(!action("Sign in again") && !action("Remove"), "CLI-only entry must stay read-only");
    action("Check").click();
    await waitForState(() => query(card).innerText.includes("accepted"), "CLI check result");
    const accountFetch = window.fetch;
    for (const [status, code, delay, expected] of [
      [402, "payment_required", 60, "credit and spending limits"],
      [429, "model_limited", 120, "Wait at least 2 min"],
      [429, "model_limited", "sample-error", "Wait before retrying"],
      [422, "provider_forbidden", null, "denied access"],
      [504, "provider_timeout", null, "timed out"],
      [502, "provider_unavailable", null, "is unavailable"],
    ]) {
      window.fetch = async (target, options) => String(target).endsWith("/check")
        ? json({ code, retry_after_seconds: delay, error: "sample-error" }, status)
        : accountFetch(target, options);
      action("Check").click();
      await waitForState(() => !query(card).inert && query(card).innerText.includes(expected), code);
      verifyPrivate();
    }
    window.fetch = accountFetch;
    const addFree = async () => {
      query("#models-add-provider-btn").click();
      query('#models-add-wizard [data-provider="openrouter_free"]').click();
      await ready("#model-account-label");
    };
    await addFree();
    query("#model-account-label").value = "Travel";
    const key = query(credential);
    expect(key.type === "password" && !key.name && key.autocomplete === "off", "protected input");
    key.value = "sample-error";
    submit();
    await waitForState(() => query(dialog + " [role=alert]")?.textContent.length > 0, "safe error");
    expect(!key.value, "clear key even on failure");
    verifyPrivate();
    key.value = "sample-key";
    submit();
    await closed();
    expect(query(card).innerText.includes("Travel"), "refresh after add");
    expect(query(card).scrollWidth <= query(card).clientWidth + 1, "account panel overflow");
    action("Sign in again").click();
    query(credential).value = "sample-key";
    submit();
    await closed();
    expect(accountActions.includes("/named%3Ablue/reconnect"), "encoded reconnect");
    const begin = () => {
      action("Sign in again").click();
      action("Sign in with OpenRouter", dialog).click();
    };
    begin();
    const link = await ready(dialog + " a");
    expect(link.href === signInUrl && link.rel.includes("noreferrer"), "explicit provider link");
    const code = query(credential);
    code.value = "sample-code";
    submit();
    query(dialog + " form")?.requestSubmit();
    await closed();
    verifyPrivate();
    expect(!code.value && accountActions.filter((a) => a === "/complete").length === 1, "single-use completion");

    begin();
    await ready(dialog + " a");
    query(credential).value = "sample-error";
    submit();
    await waitForState(() => query(dialog + " [role=alert]")?.innerText.includes("fresh code"), "failed sign-in restarts");
    verifyPrivate();
    expect(!query(dialog + " a"), "spent code flow removed");
    action("Cancel", dialog).click();
    await closed();
    begin();
    await ready(dialog + " a");
    const attempts = accountActions.filter((a) => a === "/complete").length;
    query(credential).value = "https://example.invalid/?code=sample-error";
    submit();
    expect(accountActions.filter((a) => a === "/complete").length === attempts &&
      !query(dialog + " a"), "never forward a callback URL as a code");
    verifyPrivate();
    action("Cancel", dialog).click();
    invalidSignIn = true;
    begin();
    await waitForState(() => query(dialog + " [role=alert]")?.innerText.includes("Could not start"), "invalid URL rejected");
    expect(!query(dialog + " a"), "unexpected link accepted");
    action("Cancel", dialog).click();
    invalidSignIn = false;
    expires = 0.1;
    begin();
    await waitForState(() => query(dialog + " [role=alert]")?.innerText.includes("expired"), "expired sign-in cleared");
    action("Cancel", dialog).click();
    expires = 600;
    begin();
    await ready(dialog + " a");
    query(dialog).dispatchEvent(new Event("cancel", { cancelable: true }));
    await closed();
    expect(accountActions.filter((a) => a === "/cancel").length === 4, "invalid, expired and cancelled requests discarded");
    action("Remove").click();
    action("Cancel", dialog).click();
    expect(query(card).innerText.includes("Travel"), "remove must ask for confirmation");
    action("Remove").click();
    submit();
    await closed();
    expect(!action("Remove") && !query(card).innerText.includes("Travel"), "refresh after remove");
    await addFree();
    query("#model-account-label").value = "Travel";
    let resolve;
    lateSignIn = new Promise((done) => { resolve = done; });
    action("Sign in with OpenRouter", dialog).click();
    location.hash = "#/work";
    await ready('[data-project-card="p_notes"]');
    resolve();
    await waitForState(() => accountActions.filter((a) => a === "/cancel").length === 5, "late request cancelled");
    expect(!query(dialog), "sign-in persisted after navigation");
    verifyPrivate();
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-accounts.js",
        driver,
        "account-management-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn model_connections_review_chat_draft_and_guard_work_launch_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const hintOfChat = "#chat-model-connection-hint";
    const { account: chat } = boxKit;
    const project = () => boxKit.value("chat-composer-project");
    const pin = "#work-launch-connection";
    const hint = pin + "-hint";
    const preset = "#work-launch-preset";
    const submit = "[data-launcher-submit]";
    const launcher = 'dialog[data-work-dialog="launcher"][open]';
    const open = '[data-work-launcher="p_notes"]';
    const quick = '[data-work-start="p_notes"]';
    const composer = "#work-composer-input";
    const profile = '.work-session-meta a[href="#/models"]';
    const text = "Review the setup guide";
    const input = (field, value) => {
      query(field).value = value;
      query(field).dispatchEvent(new Event("input", { bubbles: true }));
    };
    const close = async () => {
      query(launcher).close();
      await waitForState(() => !query(pin), "launcher closed");
    };
    const enter = (field) => query(field).dispatchEvent(new KeyboardEvent("keydown", {
      key: "Enter", cancelable: true, ctrlKey: field === "#work-launch-prompt",
    }));
    const shows = (selector, phrase) => Boolean(query(selector)?.innerText.includes(phrase));
    const fits = (selector) => expect(query(selector).scrollWidth <= query(selector).clientWidth + 1, selector + " overflow");
    const startSession = () => waitForState(() =>
      location.hash.startsWith("#/work/s/") && shows(profile, "Studio") && shows(profile, "OpenRouter Free"), "pinned session");
    report.model_connections.push({ ...account, id: "named:blue", managed: true, ready: false, label: "Studio" });
    const fetchPreview = window.fetch;
    window.fetch = async (target, options) => {
      const url = new URL(target, location.href);
      if (url.pathname.endsWith("/messages") && url.searchParams.get("thread_id") === "th-main") {
        return json({ messages: [{ id: 510, sender: "assistant", content: "Partial response", stopped: true }] });
      }
      return fetchPreview(target, options);
    };
    location.hash = "#/";
    await ready("#chat-model-picker:enabled");
    expect(!chat() && query("#chat-send-btn").getAttribute("aria-label") === "Send", "normal Chat defaults preserved");
    await boxKit.use("freehand");
    expect(!await boxKit.workOnly("Studio (CLI)"), "an account that FreeHand cannot use here was offered");
    await boxKit.use("omp");
    await ready(".chat-continue-btn");
    const studio = await boxKit.workOnly("Studio (CLI)");
    const offered = [...document.querySelectorAll("#chat-model-picker-menu .model-row-name")].map((node) => node.textContent);
    expect(studio && !offered.includes("Studio") && !offered.includes("Studio (Eva)"), "distinct duplicate names and unavailable account: " + offered);
    const thread = (title) => document.querySelector(`#one-list [data-chat-title="${title}"] .chat-thread-item`);
    studio.click();
    await waitForState(() => chat() === cliId, "the account for Work");
    await ready("#chat-composer-project:enabled");
    await boxKit.pick("chat-composer-project", "none");
    input("#chat-input", "/inställningar Lägg till ett modellkonto");
    expect(shows("#chat-send-btn", "Settings guide") && !query("#chat-send-btn").disabled,
      "local guide works without a target for the named account");
    enter("#chat-input");
    const guide = await ready("dialog.settings-guide[open]");
    expect(guide.lang === "sv" && query("#guide-result a")?.hash === "#/models" && location.hash === "#/chat/eva/th-main",
      "Swedish setup opens a local preview before any handoff");
    guide.dispatchEvent(new Event("cancel", { cancelable: true }));
    expect(!query("dialog.settings-guide[open]") && !chatSends && !creates.length && chat() === cliId,
      "guide keeps the existing selection private and intact");
    input("#chat-input", text);
    enter("#chat-input");
    expect(query("#chat-send-btn").disabled && !chatSends && !creates.length && location.hash === "#/chat/eva/th-main",
      "missing project cannot send on another agent");
    await boxKit.pick("chat-composer-project", "p_notes");
    input("#chat-input", text);
    expect(!query(".chat-continue-btn"), "Continue cannot redirect an existing Chat to a new session");
    thread("Morning check-in").click();
    await waitForState(() => thread("Morning check-in")?.classList.contains("is-active") && !chat(),
      "different thread has its own composer");
    expect(!query("#chat-input").value && !project(), "no draft or target leaked");
    input("#chat-input", "Different task");
    query(".chat-new-btn").click();
    expect(!chat() && !query("#chat-input").value, "new conversation starts with its own destination");
    thread("General").click();
    await waitForState(() => chat() === cliId && query("#chat-input")?.value === text &&
      project() === "p_notes", "return to named draft");
    expect(!query(".chat-continue-btn") && !chatSends && !creates.length, "thread changes never send a draft");
    expect(shows("#chat-send-btn", "Review in Work") && !(await boxKit.list("chat-plus")).includes("work"), "Chat handoff is explicit");
    expect(shows(hintOfChat, "OMP") && shows(hintOfChat, "OpenRouter Free"), "effective account and agent");
    expect(shows(hintOfChat, "read, write and edit local files") &&
      shows(hintOfChat, "GitHub") && shows(hintOfChat, "Eva Native"), "connected Chat tool boundary");
    fits("#chat-composer-form");
    expect(!query("#chat-send-btn").disabled, "valid Chat choice allows review");
    enter("#chat-input");
    await ready(pin);
    expect(location.hash === "#/work?launch=review", "draft, project and connection must stay in memory");
    expect(!chatSends && !creates.length, "review must not send anything");
    expect(query(pin).value === cliId && query("#work-launch-project").value === "p_notes" &&
      query("#work-launch-prompt").value === text && query(preset).value === "fast", "exact reviewed draft and project preset");
    expect(query("#work-launch-worktree").checked && query("#work-launch-advisor").checked &&
      query('input[data-trust="ask"]').checked, "project choices preserved");
    expect(query(submit).disabled && shows(hint, "Default preset") && shows(hint, "Advisor"), "explain incompatible settings");
    expect(!query("#work-launch-preset-uses").innerText, "no contradictory provider claims");
    expect(shows(hint, "read, write and edit local files") && shows(hint, "Select individual project tools") &&
      shows(hint, "GitHub"), "OMP limitations visible before launch even with a conflict");
    enter("#work-launch-prompt");
    expect(!creates.length, "keyboard cannot bypass conflicts");
    await close();
    location.hash = "#/";
    await waitForState(() => chat() === cliId && !query("#chat-send-btn").disabled, "draft restored");
    expect(query("#chat-input").value === text, "cancel keeps draft");
    query("#chat-send-btn").click();
    await ready(pin);
    choose(preset, "default");
    query("#work-launch-advisor").click();
    await waitForState(() => !query(submit).disabled, "compatible launch");
    fits(launcher);
    unavailable = true;
    query(submit).click();
    await waitForState(() => shows(hint, "Could not verify"), "stale metadata blocks launch");
    expect(!creates.length && query("#work-launch-prompt").value === text, "failed recheck preserves draft");
    unavailable = false;
    query(hint + " button").click();
    await waitForState(() => !query(submit).disabled, "connection recovered");
    query("#work-launch-remember").click();
    query(submit).click();
    await startSession();
    const actual = creates[0];
    expect(!chatSends && creates.length === 1 && actual?.project_id === "p_notes" && actual?.model_connection === cliId &&
      actual?.trust_mode === "ask" && actual?.harness === "omp" && actual?.preset === "default" &&
      !actual?.advisor && actual?.worktree && actual?.prompt === text && !actual.session_only, "one exact Work creation");
    location.hash = "#/";
    await ready("#chat-model-picker:enabled");
    expect(!query("#chat-input").value && !chat(), "draft and pin clear on success");
    await ready(".chat-continue-btn");
    thread("Morning check-in").click();
    await waitForState(() => query("#chat-input")?.value === "Different task", "other unsent draft was preserved");
    location.hash = "#/work";
    await ready(quick);
    expect(query(quick).getAttribute("aria-label").includes("read, write and edit local files") &&
      query(".work-project-account").title.includes("GitHub"), "saved connection quick start names tool limits");
    query(quick).click();
    await startSession();
    expect(creates.length === 2 && creates[1].model_connection === cliId && creates[1].harness === "omp", "quick start retains pin");
    report.model_connections = [];
    location.hash = "#/work/s/ws_fail1";
    await waitForState(() => shows(".work-session-meta", "Missing connection"), "stopped missing account");
    input(composer, "Continue");
    expect(query("[data-session-resume]").disabled && query("[data-composer-send]").disabled && query(profile),
      "missing connection blocks resume and send with a path to Models");
    location.hash = "#/work";
    (await ready(quick)).click();
    await ready(pin);
    expect(query(pin).value === cliId && query(submit).disabled && creates.length === 2, "missing pin cannot silently fall back");
    await ready(hint + " button:enabled");
    report.model_connections = [{...account, ready: false, detail: "Reconnect this account in Models."}];
    query(hint + " button").click();
    await waitForState(() => shows(hint, "Reconnect this account"), "unready pin details");
    expect(query(submit).disabled && query(pin).value === cliId, "pinned account must be ready");
    choose(pin, "");
    expect(!query(submit).disabled, "explicit Agent default allowed");
    expect(!query("#work-launch-remember").checked, "a different account starts as session-only");
    query("#work-launch-remember").click();
    query(submit).click();
    await waitForState(() => creates.length === 3 && location.hash.startsWith("#/work/s/") &&
      shows(".work-session-meta", "OMP") && !query(profile), "default session created");
    expect(creates[2].model_connection === "" && !creates[2].session_only, "saving Agent default clears the profile pin");

    report.model_connections = [account];
    report.connection_support.freehand = { supported: true, detail: "" };
    level = "turbo";
    location.hash = "#/work";
    (await ready(open)).click();
    await ready(pin);
    query('[data-harness="freehand"]').click();
    choose(pin, cliId);
    choose(preset, "default");
    query("#work-launch-advisor").click();
    expect(query(submit).disabled && !query("input[data-trust]:checked") && shows(launcher + " .work-access", "Choose access") &&
      shows(hint, "FreeHand's own settings") && shows(hint, "without asking"), "FreeHand never raises permissions itself");
    query('[data-harness="omp"]').click();
    query('[data-harness="freehand"]').click();
    expect(!query("input[data-trust]:checked"), "going back and forth must not raise permissions either");
    choose(pin, cliId);
    query('input[data-trust="experienced_engineer"]').click();
    await waitForState(() => !query(submit).disabled, "FreeHand explicit compatible trust");
    expect(shows(hint, "without asking") && shows(hint, "GitHub") && shows(hint, "Eva Native"),
      "FreeHand keeps commands and plugin guidance visible once eligible");
    query('[data-harness="omp"]').click();
    query('input[data-trust="ask"]').click();
    query('[data-harness="codex"]').click();
    expect(query("input[data-trust]:checked")?.value === "strict" && shows(launcher + " .work-access", "Read only") &&
      !query('input[data-trust="ask"]'), "Codex cannot ask first, so asking becomes reading");
    query('[data-harness="claude"]').click();
    expect(query(submit).disabled && query(pin).value === cliId, "unsupported agent never silently resets account");
    choose("#work-launch-project", "p_api");
    choose(pin, cliId);
    expect(query(submit).disabled && shows(hint, "sandbox"), "mandatory sandbox remains intact");
    await close();
    old = true;
    location.hash = "#/";
    await ready("#chat-send-btn");
    location.hash = "#/work";
    (await ready(open)).click();
    await ready(launcher + ' [data-launcher-submit][aria-busy="false"]');
    expect(!query(pin), "legacy host has no named accounts");
    await close();
    saved = cliId;
    location.hash = "#/work/p/p_notes";
    await waitForState(() => shows("#main-content h1", "notes-app"), "filtered project");
    (await ready(quick)).click();
    await ready(pin);
    expect(query(pin).value === cliId && query(submit).disabled && creates.length === 3, "legacy host cannot start a stale pin");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-model-connections.js",
        driver,
        "work-connections-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn work_sends_once_when_enter_precedes_account_loading_and_keeps_unverified_drafts() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const preview = window.fetch;
    const checks = [], sent = [];
    window.fetch = async (target, options = {}) => {
      const path = new URL(target, location.href).pathname;
      if (path === accountPath) return new Promise(resolve => checks.push(resolve));
      if (path.endsWith("/input")) sent.push(JSON.parse(options.body));
      return preview(target, options);
    };
    for (const available of [true, false]) {
      const launch = await browserFetch(workPath, {
        method: "POST", headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ project_id: "p_notes", harness: "omp", preset: "default", trust_mode: "strict" }),
      });
      saved = cliId;
      const id = (await launch.json()).session.id;
      location.hash = "#/work/s/" + id;
      await waitForState(() => checks.length === 1, "initial account lookup");
      const input = query("#work-composer-input");
      const draft = available ? "Read the sample" : "Keep this draft";
      input.value = draft;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      const send = query("[data-composer-send]");
      expect(!send.disabled, "cannot request a send while checking the account");
      expect(query(".work-composer-hint").innerText.includes("Checking"), "missing account progress");
      const enter = () => input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
      if (available) enter(); else send.click();
      enter();
      expect(input.disabled && send.disabled && checks.length === 2, "one verification per send");
      expect(sent.length === (available ? 0 : 1), "sent before verification");
      if (checks.length !== 2) throw new Error("Missing send-time check");
      const [initial, current] = checks.splice(0);
      current(json(available ? report : { ...report, model_connections: [] }));
      await waitForState(() => !input.disabled, "send settled");
      initial(json(report));
      await new Promise(resolve => setTimeout(resolve, 30));
      expect(sent.length === 1 && sent[0].message === "Read the sample" && sent[0].submission_id,
        "lost or duplicate input");
      if (available) {
        expect(!input.value, "delivered message stayed in the composer");
      } else {
        expect(input.value === draft && send.disabled, "stale account result re-enabled send or lost the draft");
        expect(query(".work-session-banner").innerText.includes("saved connection is missing"),
          "missing connection needs a recovery notice");
      }
    }
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-work-early-send.js",
        driver,
        "work-early-send-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn live_omp_picker_filters_by_provider_and_preserves_draft_across_switches() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-live-model.js",
        concat!(include_str!("fixtures/model-connections.js"), include_str!("fixtures/model-menu-common.js"), include_str!("fixtures/live-model.js")),
        "live-model-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn a_chatgpt_plan_that_eva_native_uses_is_an_account_like_every_other() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-lent-sign-in.js",
        concat!(include_str!("fixtures/model-connections.js"), include_str!("fixtures/model-menu-common.js"), include_str!("fixtures/lent-sign-in.js")),
        "lent-sign-in-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn work_starts_with_the_chosen_default_and_a_project_keeps_its_own_model() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-work-default.js",
        concat!(include_str!("fixtures/model-connections.js"), include_str!("fixtures/model-menu-common.js"), include_str!("fixtures/work-default.js")),
        "work-default-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn vertex_guide_and_omp_work_default_keep_existing_routes_separate() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-vertex-work.js",
        concat!(include_str!("fixtures/model-connections.js"), include_str!("fixtures/model-menu-common.js"), include_str!("fixtures/vertex-work.js")),
        "vertex-work-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn agent_default_reviews_the_right_sign_in_and_rechecks_after_a_conflict() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const api = { kind:"shared_provider", id:"studio", connection_id:"shared:studio",
      label:"Studio API", compatible_harnesses:["omp","pi"], ready:true, model:"demo/v1" };
    const personal = { kind:"vendor_profile", id:"vp_"+"a".repeat(32), agent:"omp",
      label:"Personal", is_default:true, ready:true };
    const other = { ...personal, id:"vp_"+"b".repeat(32), label:"Other profile" };
    const prior = window.fetch;
    const defaults = {local:{pi:{default_account_id:"shared:gone", default_preset:"default"}},
      "gpu-box":{eva:{default_preset:"lane:prior"}}};
    let current = personal;
    let saves = 0;
    window.fetch = async (target, options) => {
      const path = new URL(target, location.href).pathname;
      if (path === "/api/local/machines") return json({machines:[{name:"gpu-box"}]});
      if (path === "/api/local/model-router") return json({
        routes: [api,...(current ? [current] : []),
          {kind:"lane", id:"native", ready:true, label:"Local model", native_default:true},
          {kind:"lane", id:"cli", ready:true, label:"CLI only", native_default:false}],
        active_default:current,
      });
      if (path === "/api/local/harness-defaults") {
        if (options?.method === "PUT") {
          saves++;
          const body = JSON.parse(options.body);
          expect(body.machine === "local" && body.harness === "omp" && body.default_account_id === api.connection_id &&
            body.expected_preferred === current.id, "different account or agent than reviewed");
          if (current === personal) {
            current = other;
            return json({error:"Review the preferred sign-in."},409);
          }
          defaults.local.omp = body;
          current = null;
        }
        return json({defaults, harnesses:[{id:"omp",label:"OMP"}, {id:"pi",label:"Pi"},
          {id:"codex",label:"Codex"}, {id:"harness",label:"Eva Native"}]});
      }
      return prior(target, options);
    };
    location.hash = "#/models?tab=agents";
    const picker = "#agent-default-omp";
    const confirm = "#agent-default-confirm";
    const save = selector => query(selector).closest(".models-agent-controls").querySelector("button.btn");
    await waitForState(() => query(picker)?.value === personal.id, "preferred sign-in");
    const machine = name => [...document.querySelectorAll(".models-machine-pills button")].find(b => b.textContent === name);
    expect(!query("#agent-default-codex") && query('#agent-default-eva option[value="lane:native"]') &&
      !query('#agent-default-eva option[value="lane:cli"]') && save("#agent-default-eva").disabled,
      "inapplicable model or unchanged choice can be saved");
    machine("gpu-box").click();
    expect((await ready("#paired-agent-defaults")).textContent.includes("Open Models on gpu-box") &&
      !query(".models-agent-controls") && !query("#models-install-batteries-btn") && !saves,
      "local settings presented as paired controls");
    machine("This computer").click();
    await waitForState(() => query(picker)?.value === personal.id, "restored local settings");
    expect(save(picker).disabled && save("#agent-default-pi").disabled, "unavailable default saved");
    expect(!query("#agent-default-pi").textContent.includes("shared:gone"), "raw unavailable id shown");
    const review = async () => {
      choose(picker,api.connection_id);
      save(picker).click();
      const dialog = await ready(confirm);
      expect(dialog.textContent.includes(current.label) && dialog.textContent.includes(api.label) &&
        dialog.textContent.includes("API usage") && dialog.scrollWidth <= dialog.clientWidth + 1,
        "default review missing names, price warning or width constraint");
    };
    await review();
    query(confirm + " .wizard-foot .quiet").click();
    expect(!saves && query(picker).value === personal.id, "cancelling replaced the preferred sign-in");
    await review();
    query(confirm + " .wizard-foot .primary").click();
    await waitForState(() => query(picker)?.value === other.id, "refresh conflicting preference");
    expect(saves === 1 && !defaults.local.omp, "conflict replaced a newer choice");
    await review();
    query(confirm + " .wizard-foot .primary").click();
    await waitForState(() => !current && query(picker)?.value === api.connection_id, "save reviewed connection");
    expect(saves === 2 && !chatSends && !accountActions.length, "extra account change or prompt");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-agent-default-review.js",
        driver,
        "agent-default-review-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn freehand_work_default_preserves_chat_and_global_replacement_needs_review() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-freehand-default.js",
        concat!(include_str!("fixtures/model-connections.js"), include_str!("fixtures/freehand-default.js")),
        "freehand-default-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn work_switches_inherited_shared_accounts_per_agent_and_preserves_explicit_choices() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const shared = label => ({
      id: "shared:" + label.toLowerCase(), label, model: label.toLowerCase() + "/demo",
      provider: "Compatible", billing: "Local · " + label.toLowerCase() + "/demo",
      keyless: true, shared: true, ready: true,
    });
    const studio = shared("Studio"), budget = shared("Budget");
    const native = row => ({
      harness:"eva", name:"lane:" + row.id.slice(7), ready:true, label:row.label, source:"shared_provider",
    });
    saved = studio.id;
    Object.assign(report, {
      model_connections:[studio, budget], vendor_profiles:[],
      default_harnesses:{
        omp:{preset:"default",model_connection:budget.id,connection_id:budget.id},
        eva:{preset:native(budget).name,model_connection:"",connection_id:budget.id},
      },
    });
    const preview = window.fetch;
    let profile = {harness:"omp",preset:"default",model_connection:studio.id};
    window.fetch = async (target, options) => {
      const path = new URL(target, location.href).pathname;
      const response = await preview(target, options);
      if (path === "/api/local/presets") {
        const data = await response.json();
        data.presets.push(native(studio), native(budget));
        return json(data);
      }
      if (path === workPath && options?.method !== "POST") {
        const data = await response.json();
        if (data.projects) data.projects.find(p => p.id === "p_notes").last_profile = profile;
        return json(data);
      }
      return response;
    };
    const pin = "#work-launch-connection", preset = "#work-launch-preset", submit = "[data-launcher-submit]";
    const agent = id => query('[data-harness="' + id + '"]').click();
    const open = async (control = "launcher") => {
      location.hash = "#/work";
      (await ready('[data-work-' + control + '="p_notes"]')).click();
      await ready(preset);
    };
    const close = async () => {
      query('dialog[data-work-dialog="launcher"]').close();
      location.hash = "#/today";
      await waitForState(() => !query('[data-work-launcher="p_notes"]'), "left Work");
    };
    await open();
    await waitForState(() => query(pin)?.value === studio.id && !query(submit).disabled, "saved account");
    expect(query(pin + " optgroup").label === "API accounts" && !query(pin + "-hint").textContent.includes("OpenRouter"),
      "local accounts mislabeled as OpenRouter Free");
    agent("eva");
    expect(!query(pin) && query(preset).value === native(budget).name && !query(submit).disabled,
      "a saved OMP connection blocked Eva Native's own default");
    agent("omp");
    expect(query(pin).value === studio.id && !query(submit).disabled, "lost the saved account on return");
    choose(pin, budget.id);
    agent("eva");
    expect(query(pin).value === budget.id && query(submit).disabled &&
      query(pin + "-hint").textContent.includes("Eva Native model preset"), "explicit account silently replaced");
    agent("omp");
    expect(query(pin).value === budget.id && !query(submit).disabled, "lost explicit account on return");
    await close();
    report.model_connections = [account];
    await open();
    await ready(pin + "-hint button:enabled");
    expect(query(pin + " optgroup").label === "OpenRouter Free" && query(pin).selectedOptions[0].parentNode === query(pin),
      "missing account grouped with unrelated providers");
    agent("eva");
    expect(query(pin)?.value === studio.id && query(submit).disabled, "missing pin silently replaced");
    await close();
    report.model_connections = [budget];
    profile = {harness:"eva",preset:"lane:removed",model_connection:""};
    await open("start");
    await ready('[data-launcher-submit][aria-busy="false"]');
    expect(query(preset).value === "lane:removed" && query(submit).disabled &&
      query(preset).selectedOptions[0].textContent === "Saved model (unavailable)", "unavailable model silently replaced");
    choose(preset, native(budget).name);
    expect(!query(submit).disabled && !creates.length && !chatSends, "explicit recovery didn't unlock Start");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-work-defaults.js",
        driver,
        "work-defaults-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn model_connections_recover_without_redirecting_session_or_losing_draft() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const session = "#/work/s/ws_fail1";
    const field = "#work-composer-input";
    const review = "[data-connection-review]";
    const resume = "[data-session-resume]";
    const pin = "#work-launch-connection";
    const prompt = "#work-launch-prompt";
    const draft = "Draft only, no previous conversation";
    const edit = (selector, value) => {
      query(selector).value = value;
      query(selector).dispatchEvent(new Event("input", { bubbles: true }));
    };
    const opensModels = async (selector) => {
      query(selector).click();
      await ready("#model-accounts");
      history.back();
    };
    saved = cliId;
    report.model_connections = [];
    report.connection_support.omp.detail = "OMP can only read, write and edit local files. Eva plugins, including GitHub, are unavailable here.";
    const getPreview = window.fetch;
    window.fetch = async (target, options) => {
      const response = await getPreview(target, options);
      if (new URL(target, location.href).pathname !== workPath + "/ws_fail1") return response;
      const data = await response.json();
      data.session.last_error = "OpenRouter rate limit (429). Wait at least 2 minutes before retrying.";
      return json(data);
    };
    location.hash = session;
    await ready(review);
    edit(field, draft);

    // Resolve the older read *after* a successful refresh. It cannot
    // replace the newer account status, or edit the session identity.
    const real = window.fetch;
    let release;
    const slow = new Promise((resolve) => { release = resolve; });
    let count = 0;
    window.fetch = async (...args) => {
      if (args[0] === accountPath && !count++) {
        const response = await real(...args);
        await slow;
        return response;
      }
      return real(...args);
    };
    const refresh = Array.from(document.querySelectorAll(".work-session-banner button"))
      .find((button) => button.textContent === "Refresh");
    refresh.click();
    report.model_connections = [account];
    changeAccount("Travel");
    refresh.click();
    const recovered = () => !query(resume)?.disabled && query('[data-banner-kind="failed"] ' + review) &&
      !query(".work-session-banner")?.innerText.includes("Model connection unavailable");
    await waitForState(recovered, "newer account status");
    release();
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    expect(recovered() && query(field).value === draft, "late read overwrote a newer check");
    window.fetch = real;
    const failed = query('[data-banner-kind="failed"]');
    expect(failed.innerText.includes("Wait at least 2 minutes") && failed.innerText.includes("Resume keeps this account") &&
      failed.innerText.includes("unsent draft") && failed.innerText.includes("read, write and edit local files") &&
      failed.innerText.includes("GitHub") && failed.innerText.includes("Eva Native"), "failed connection recovery and tools");
    expect(failed.scrollWidth <= failed.clientWidth + 1, "failed connection banner overflow");
    query(review).click();
    await ready(pin);
    expect(query(pin).value === cliId && query(prompt).value === draft, "review keeps the active account and draft");
    choose(pin, "named:blue");
    expect(query(pin).value === "named:blue" && !creates.length && !chatSends, "account changes cannot replay a failed turn");
    history.back();
    await waitForState(recovered, "original failed session after review");
    expect(query(field).value === draft && query(".work-session-meta").innerText.includes("Studio") &&
      !creates.length && !chatSends, "cancelling account change keeps the draft and original account");

    report.model_connections = [];
    await opensModels('.work-session-meta a[href="#/models"]');
    await ready(review);
    expect(query(field).value === draft && query(resume).disabled, "unsent draft must survive a detour to Models");
    query(review).click();
    await ready(pin);
    expect(query(prompt).value === draft && query("#work-launch-project").value === "p_notes" &&
      query(pin).value === cliId && query("[data-launcher-submit]").disabled, "review only the draft with no automatic account switch");
    expect(location.hash === "#/work?launch=review" && !creates.length && !chatSends, "no implicit launch or IDs in navigation");
    const updated = "Edited while reviewing";
    edit(prompt, updated);
    choose("#work-launch-preset", "default");
    query('input[data-trust="strict"]').click();
    await opensModels('#work-launch-connection-hint a[href="#/models"]');
    await ready(pin);
    expect(query(prompt).value === updated && query(pin).value === cliId &&
      query("#work-launch-preset").value === "default" && query('input[data-trust="strict"]').checked,
      "launcher options lost after opening Models");
    history.back();
    await ready(review);
    expect(query(field).value === draft && location.hash === session && !creates.length && !chatSends,
      "review must leave original session and draft untouched");
    location.hash = "#/work/s/ws_int1";
    await waitForState(() => query(".work-session-meta")?.innerText.includes("example-api"), "another conversation");
    const kept = Object.keys(sessionStorage).filter(name => sessionStorage[name].includes(draft));
    expect(!query(field).value && !JSON.stringify(localStorage).includes(draft) &&
      kept.length === 1 && session.endsWith("/" + kept[0].split(".").pop()),
      "a draft stays with its own conversation, in this tab only");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-connection-recovery.js",
        driver,
        "work-connection-recovery-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn work_api_handoff_returns_to_the_named_chat_account() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping Chat handoff test. No headless browser installed.");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const { account: chat } = boxKit;
    const pin = "#work-launch-connection";
    const selected = { id: "vp_" + "1".repeat(32), agent: "omp", label: "Writing",
      installed: true, ready: true, state: "ready", chat_allowed: true, billing: "OMP profile" };
    const separate = { ...selected, id: "vp_" + "2".repeat(32), label: "Workshop" };
    report.vendor_profiles = [selected, separate];
    const history = [
      { id: 11, sender: "user", content: "Check headings", route_engine: "omp", route_profile: selected.id },
      { id: 12, sender: "assistant", content: "Original answer" },
    ];
    const posts = [];
    const preview = window.fetch;
    window.fetch = async (target, options = {}) => {
      const url = new URL(target, location.href);
      if (url.origin !== location.origin) throw new Error("Expected local preview");
      if (url.pathname.endsWith("/threads")) return json(options.method === "POST"
        ? { thread: { id: "th-created", title: "Test" } }
        : { threads: populated ? [{ id: "th-main", title: "General" }] : [] });
      if (url.pathname.endsWith("/messages")) {
        return json({ messages: populated && url.searchParams.get("thread_id") === "th-main" ? history : [] });
      }
      if (url.pathname.includes("/chat") && options.method === "POST") {
        posts.push({ path: url.pathname, body: JSON.parse(options.body) });
        return json({}, 409);
      }
      return preview(target, options);
    };
    const type = (value) => {
      query("#chat-input").value = value;
      query("#chat-input").dispatchEvent(new Event("input", { bubbles: true }));
    };
    location.hash = "#/";
    await ready("#chat-model-picker:enabled");
    if (populated) {
      await waitForState(() => chat() === selected.id && document.body.innerText.includes("Original answer"),
        "inherited sign-in");
    } else {
      await boxKit.use("omp", selected.id);
    }
    (await boxKit.workOnly("Studio")).click();
    await boxKit.pick("chat-composer-project", "p_notes");
    type("Review the example");
    await waitForState(() => !query("#chat-send-btn").disabled, "the review is ready");
    query("#chat-send-btn").click();
    await ready(pin);
    expect(query(pin).value === cliId && !posts.length && !creates.length, "review did not send");
    if (!populated) {
      query('dialog[data-work-dialog="launcher"]').close();
      location.hash = "#/";
      await waitForState(() => chat() === cliId && !query("#chat-send-btn").disabled, "review after cancel");
      expect(query("#chat-input").value === "Review the example" && !creates.length && !posts.length,
        "cancel lost the draft or sent a request");
      query("#chat-send-btn").click();
      await ready(pin);
    }
    choose("#work-launch-preset", "default");
    if (query("#work-launch-advisor").checked) query("#work-launch-advisor").click();
    if (populated) choose(pin, separate.id);
    (await ready("[data-launcher-submit]:enabled")).click();
    await waitForState(() => location.hash.startsWith("#/work/s/"), "Work session");
    expect(creates.length === 1 && creates[0].model_connection === (populated ? separate.id : cliId) &&
      creates[0].prompt === "Review the example" && !posts.length, "wrong Work destination or prompt");
    if (olderHost) {
      old = true;
      location.hash = "#/";
      await waitForState(() => query("#chat-model-hint")?.classList.contains("is-blocked"), "account check unavailable");
      expect(chat() === selected.id && query("#chat-send-btn")?.disabled &&
        !posts.length, "older host switched the Chat account");
      location.hash = "#/settings";
      await ready("#settings-guide-open");
      old = false;
    }
    location.hash = "#/";
    await waitForState(() => chat() === selected.id, "the sign-in of this chat");
    await waitForState(() => !query("#chat-send-btn").disabled &&
      (!populated || document.body.innerText.includes("Original answer")), "Chat restored");
    expect(!query("#chat-input").value && chat() === selected.id, "Work draft cleared but Chat shows " + chat());
    const form = query("#chat-composer-form");
    expect(form.scrollWidth <= form.clientWidth + 1, "composer overflow");
    type("Check the draft");
    query("#chat-send-btn").click();
    await waitForState(() => posts.length || query("#chat-handoff[open]"), "next Chat request");
    const route = posts[0]?.body?.route;
    expect(posts.length === 1 && posts[0].path.endsWith("/chat/routed/stream") &&
      posts[0].body.thread_id === (populated ? "th-main" : "th-created") &&
      route?.agent === "omp" && route.profile_id === selected.id && route.confirm_history === false,
      query("#chat-handoff[open]") ? "unexpected history switch" : "wrong Chat account: " + route?.profile_id);
    "##
    );
    for (populated, older_host) in [(false, false), (true, false), (true, true)] {
        run_headless_driver_for_scenario(
            browser_bin,
            PreviewScenario::Default,
            "#/today",
            "/test-work-to-chat.js",
            &format!("const populated = {populated}, olderHost = {older_host};\n{driver}"),
            "work-to-chat-result",
            &[("1280,800", false), ("390,844", true), ("320,640", false)],
        );
    }
}

#[test]
fn work_vendor_sign_ins_keep_the_agent_account_and_unsent_draft_across_recovery() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const pin = "#work-launch-connection";
    const hint = pin + "-hint";
    const submit = "[data-launcher-submit]";
    const prompt = "#work-launch-prompt";
    const field = "#work-composer-input";
    const open = '[data-work-launcher="p_notes"]';
    const quick = '[data-work-start="p_notes"]';
    const review = "[data-connection-review]";
    const resume = "[data-session-resume]";
    const draft = "Check the setup guide against the example project.";
    const edit = (selector, value) => {
      query(selector).value = value;
      query(selector).dispatchEvent(new Event("input", { bubbles: true }));
    };
    const shows = (selector, text) => query(selector)?.innerText.includes(text);
    const fits = (...selectors) => {
      for (const selector of selectors) {
        const element = query(selector);
        expect(element && element.scrollWidth <= element.clientWidth + 1, selector + " overflow");
      }
    };
    const signed = (n, agent, label, existing = false) => ({
      id: "vp_" + String(n).repeat(32), agent, label, installed: true, ready: true, state: "ready", existing,
      billing: agent === "omp" ? "OMP profile" : agent === "claude" ? "Claude account" : "ChatGPT account",
    });
    const main = signed(1, "codex", "Everyday", true);
    const other = signed(2, "codex", "Workshop");
    const unavailableAccount = { ...signed(3, "codex", "Library"), ready: false, state: "changed" };
    const omp = { ...signed(4, "omp", "Studio", true), profile: "default" };
    const claude = signed(5, "claude", "Writing");
    const freehand = signed(6, "freehand", "Drafts");
    const profiles = [main, other, unavailableAccount, omp, claude, freehand];
    report.vendor_profiles = profiles;
    saved = main.id;
    let agent = "codex";
    let resumed = 0;
    let rejectAtDispatch = "";
    const mock = window.fetch;
    window.fetch = async (target, options = {}) => {
      const url = new URL(target, location.href);
      if (url.pathname === workPath && options.method === "POST") agent = JSON.parse(options.body).harness;
      if (rejectAtDispatch && options.method === "POST" && url.pathname === workPath + "/ws_fail1/" + rejectAtDispatch) {
        // Only the daemon's final sign-in check sees the account change.
        rejectAtDispatch = "";
        report.vendor_profiles = [{ ...other, ready: false, state: "changed" }, main];
        return json({ code: "driver_start_failed", error: "The signed-in account changed." }, 409);
      }
      if (url.pathname === workPath + "/ws_fail1/resume" && options.method === "POST") resumed++;
      const response = await mock(target, options);
      if (options.method && options.method !== "GET") return response;
      if (url.pathname === workPath && !url.search) {
        const hub = await response.json();
        const p = hub.projects.find((item) => item.id === "p_notes");
        p.last_profile = { ...p.last_profile, harness: agent, preset: "default", model_connection: saved,
          trust_mode: "strict", advisor: false };
        return json(hub);
      }
      if (url.pathname === workPath + "/ws_fail1") {
        const data = await response.json();
        Object.assign(data.session, { harness: agent, preset: "default", model_connection: saved, resumable: true,
          trust_mode: "experienced_engineer", advisor: false, last_error: "The agent stopped before confirming its reply." });
        return json(data);
      }
      return response;
    };
    location.hash = "#/work";
    (await ready(open)).click();
    await waitForState(() => query(pin)?.value === main.id && !query(submit)?.disabled, "saved account ready");
    expect(shows(hint, "ChatGPT account") && shows(hint, "read-only") && !shows(hint, "OpenRouter"),
      "strict Codex capability and billing");
    expect(query(pin + " optgroup").label.includes("Codex") && query(pin).options.length === 4 &&
      query(pin + ' option[value="' + unavailableAccount.id + '"]').disabled, "only matching sign-ins, unavailable rows disabled");
    expect(query(pin).selectedOptions[0].text.includes("linked"), "host sign-in is explicit");
    const footer = query(".work-dialog-actions").getBoundingClientRect();
    expect(query(hint).getBoundingClientRect().bottom <= footer.top && footer.bottom <= innerHeight,
      "account details and launch actions visible together");
    edit(prompt, draft);
    // Another account of the same program sits with the program, one click away.
    query(".work-program > summary").click();
    query(pin).focus();
    choose(pin, other.id);
    expect(query(pin).selectedOptions[0].text.includes("separate") && document.activeElement === query(pin), "separate sign-in");
    query('[data-harness="omp"]').click();
    expect(query(submit).disabled && query(pin).value === other.id && shows(hint, "Codex"),
      "changing agent must keep and flag an incompatible account");
    const groups = Array.from(query(pin).querySelectorAll("optgroup")).map((o) => o.label);
    expect(groups.length === 2 && groups[0].includes("OMP") && groups[1].includes("OpenRouter"),
      "same label in two different groups");
    choose(pin, omp.id);
    expect(shows(hint, "OMP profile") && shows(hint, "approval rules") && !shows(hint, "only read"),
      "native OMP uses its own tools");
    choose(pin, cliId);
    expect(shows(hint, "OpenRouter Free") && shows(hint, "read, write and edit local files"),
      "OpenRouter retains controlled OMP tool boundary");
    query('[data-harness="claude"]').click();
    expect(query(submit).disabled && query(pin).value === cliId && shows(hint, "OpenRouter Free needs OMP or FreeHand"),
      "OpenRouter stays selected until explicit change");
    choose(pin, claude.id);
    expect(shows(hint, "plan mode") && !query(submit).disabled, "Claude plan mode separate from OpenRouter");
    query('[data-harness="freehand"]').click();
    choose(pin, freehand.id);
    expect(query(submit).disabled && shows(hint, "Turbo") && shows(hint, "without asking") &&
      !query("input[data-trust]:checked"), "FreeHand does not silently change trust");
    query('[data-harness="codex"]').click();
    choose(pin, other.id);
    query("#work-launch-advisor").click();
    expect(query(submit).disabled && shows(hint, "Advisor"), "advisor remains explicit");
    query("#work-launch-advisor").click();
    fits("dialog[open]", "dialog[open] .dialog-body", ".work-model-fields", hint);

    // Updating Models and going back must preserve an unsubmitted choice.
    query(hint + ' a[href="#/models"]').click();
    await ready("#model-accounts");
    history.back();
    await waitForState(() => query(pin)?.value === other.id && !query(submit)?.disabled, "restored launch");
    expect(query(prompt).value === draft && !creates.length && !chatSends, "no launch or draft loss on returning");
    report.vendor_profiles = profiles.filter((p) => p.id !== other.id);
    query(submit).click();
    await waitForState(() => shows(hint, "missing"), "missing at preflight");
    query(prompt).dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", ctrlKey: true, cancelable: true }));
    expect(!creates.length && query(pin).value === other.id && query(prompt).value === draft &&
      query(submit).disabled, "no model fallback even with keyboard submit");
    report.vendor_profiles = [...profiles, { ...other, label: "Duplicate" }];
    query(hint + " button").click();
    await ready(hint + " button:enabled");
    expect(query(submit).disabled && query(pin).value === other.id, "ambiguous ID blocks submission");
    report.vendor_profiles = profiles;
    query(hint + " button").click();
    await waitForState(() => !query(submit)?.disabled, "verified sign-in restored");
    query("#work-launch-remember").click();
    query(submit).click();
    await waitForState(() => creates.length && location.hash.startsWith("#/work/s/"), "single signed launch");
    expect(creates.length === 1 && creates[0].model_connection === other.id && creates[0].harness === "codex" &&
      creates[0].preset === "default" && creates[0].prompt === draft && creates[0].trust_mode === "strict" &&
      !creates[0].advisor && !creates[0].session_only && !chatSends, "exact launch body, agent, draft and trust");

    // A competing account must never substitute for the one that failed.
    location.hash = "#/work/s/ws_fail1";
    await waitForState(() => query(review) && !query(resume)?.disabled, "account recovery");
    edit(field, draft);
    expect(shows(".work-session-banner", "Resume keeps this sign-in") &&
      shows(".work-session-meta", "Workshop"), "failed conversation identifies the original sign-in");
    report.vendor_profiles = [{ ...other, installed: false }, main];
    query(resume).click();
    await waitForState(() => shows(".work-session-banner", "Install Codex") && query(review), "missing executable");
    expect(!resumed && query(field).value === draft && query(resume).disabled && query("[data-composer-send]").disabled,
      "missing agent prevents resume and send");
    fits(".work-session-banner", ".work-session-meta", ".work-composer");
    const send = query("[data-composer-send]");
    send.scrollIntoView({ block: "center", behavior: "instant" });
    const button = send.getBoundingClientRect();
    expect(send.contains(document.elementFromPoint(button.x + button.width / 2, button.y + button.height / 2)),
      "bottom navigation must not obscure the send button");
    query(review).click();
    await ready(hint + " button:enabled");
    expect(query(prompt).value === draft && query(pin).value === other.id && query(submit).disabled &&
      query("#work-trust-strict").checked && !query("#work-launch-remember").checked,
      "review lost the draft or account, or replayed the stopped session’s broader access");
    choose(pin, main.id);
    expect(!query(submit).disabled && creates.length === 1 && !resumed, "alternative requires a new start");
    history.back();
    await waitForState(() => query(review) && query(resume)?.disabled, "original failed sign-in unchanged");
    expect(query(field).value === draft && shows(".work-session-meta", "Workshop"), "original draft stays put");
    report.vendor_profiles = profiles;
    Array.from(document.querySelectorAll(".work-session-banner button")).find((b) => b.textContent === "Refresh").click();
    await waitForState(() => query(resume) && !query(resume).disabled, "same sign-in recovered");
    for (const action of ["resume", "input"]) {
      rejectAtDispatch = action;
      query(action === "resume" ? resume : "[data-composer-send]").click();
      await waitForState(() => shows(".work-session-banner", "Restore the original account"), "changed identity at " + action);
      expect(!rejectAtDispatch && !resumed && query(field).value === draft && query(resume).disabled &&
        query("[data-composer-send]").disabled, "the first refusal must block both actions without losing the draft");
      report.vendor_profiles = profiles;
      Array.from(document.querySelectorAll(".work-session-banner button")).find(b => b.textContent === "Refresh").click();
      await waitForState(() => query(resume) && !query(resume).disabled && !query("[data-composer-send]").disabled, "rechecked identity");
    }
    query(resume).click();
    await waitForState(() => resumed === 1, "one explicit resume");
    expect(creates.length === 1 && !chatSends && !accountActions.length, "resume did not create or edit an account");
    location.hash = "#/work";
    (await ready(quick)).click();
    await waitForState(() => creates.length === 2, "quick start");
    expect(creates[1].harness === "codex" && creates[1].model_connection === other.id,
      "quick start retains exactly the saved account");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-work-sign-ins.js",
        driver,
        "work-sign-in-result",
        &[("1280,800", false), ("375,812", true), ("320,640", false)],
    );
}

#[test]
fn pasted_secret_guards_cover_chat_work_launch_followups_and_note_fields() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const token = ["sk", "or", "v1", "fixture".repeat(4)].join("-");
    const opaque = ["testBearer", "FakeOnly"].join("");
    const password = ["mock", "42"].join("");
    const raws = [token, opaque, password];
    const safe = (text) => !raws.some((value) => text.includes(value));
    const previous = window.fetch;
    const sends = [];
    let vaults = 0;
    let releaseClear;
    window.fetch = async (target, options = {}) => {
      const url = new URL(target, location.href);
      const body = String(options.body || "");
      if (url.pathname === "/api/local/secrets/vault" && options.method === "DELETE") {
        await new Promise(resolve => { releaseClear = resolve; });
      }
      if (url.pathname === "/api/local/secrets/obfuscate") {
        expect(options.redirect === "error" && !url.search, "secret registration followed redirects or used a query");
        vaults++;
      } else {
        expect(safe(body + url.href), "a secret entered a normal request");
        if (options.method === "POST") sends.push([url.pathname, body]);
      }
      return previous(target, options);
    };
    const paste = (field, text) => {
      const data = new DataTransfer();
      data.setData("text/plain", text);
      const event = new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: data });
      field.dispatchEvent(event);
      expect(event.defaultPrevented && safe(field.value), "a paste appeared unprotected");
    };
    const edit = (field, text) => {
      field.value = text;
      field.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const privatePage = () => expect(safe(document.body.innerText + location.href
      + JSON.stringify(localStorage) + JSON.stringify(sessionStorage)), "private text outside the draft");
    const insert = (field, text, inputType) => {
      field.value = text;
      field.dispatchEvent(new InputEvent("input", { bubbles: true, inputType, data: null }));
      expect(safe(field.value), "platform insertion left a raw value");
    };
    location.hash = "#/";
    const chat = await waitForState(() => query("#chat-send-btn:not(:disabled)") && query("#chat-input"), "chat ready to send");
    const wrapped = "{\n  \"api_key\":\n    \"" + opaque + "\"\n}";
    insert(chat, wrapped, "insertFromPaste");
    expect(chat.value.includes("INLINE_SECRET") && !vaults, "mobile paste registered the entire draft");
    insert(chat, token, "insertText");
    expect(chat.value.includes(":L$$") && !vaults, "keyboard insertion without clipboard data");
    expect(query('#chat-secret-paste-bar a[href="#/models"]') && query('#chat-secret-paste-bar a[href="#/plugins"]'),
      "missing credential settings links");
    edit(chat, "");
    paste(chat, token);
    await ready("#chat-secret-paste-bar .secret-paste-chip");
    expect(chat.value.includes(":L$$"), "chat lock missing");
    privatePage();
    edit(chat, "password = ");
    paste(chat, password);
    expect(chat.value.startsWith("password = $$"), "typed label plus pasted value");
    edit(chat, "");
    paste(chat, JSON.stringify({ password }));
    expect(chat.value.includes("INLINE_SECRET"), "JSON password left visible");
    edit(chat, "");
    paste(chat, "Authorization: Bearer " + opaque);
    expect(chat.value.includes("BEARER_TOKEN"), "opaque bearer left visible");
    const previousLock = chat.value;
    edit(chat, "");
    paste(chat, token);
    query("#chat-secret-paste-bar .secret-paste-actions button").click();
    expect(chat.value === token, "explicit reveal should only change the draft");
    query("#chat-send-btn").click();
    await waitForState(() => sends.some(([p,b]) => p.endsWith("/chat/stream") && b.includes(":L$$")), "chat sent only a lock");
    privatePage();

    location.hash = "#/work";
    (await ready('[data-work-launcher="p_notes"]')).click();
    const first = await ready("#work-launch-prompt");
    insert(first, "Authorization: Bearer\t  " + opaque, "insertFromDrop");
    expect(first.value.includes("BEARER_TOKEN"), "Work drop not protected");
    edit(first, "");
    paste(first, token);
    await ready("#work-launch-secret-bar .secret-paste-chip");
    privatePage();
    (await ready("[data-launcher-submit]:enabled")).click();
    await waitForState(() => creates.length && query("#work-composer-input"), "created protected session");
    expect(creates[0].prompt.includes(":L$$"), "first Work prompt not protected");
    const follow = query("#work-composer-input");
    paste(follow, token);
    await ready("#work-secret-paste-bar .secret-paste-chip");
    await waitForState(() => query(".work-status-pill")?.textContent.includes("Ready"), "ready for follow-up");
    query("[data-composer-send]").click();
    await waitForState(() => sends.some(([p,b]) => p.endsWith("/input") && b.includes(":L$$")), "sent protected follow-up");
    await waitForState(() => query("#work-secret-paste-bar")?.hidden, "draft chip cleared");
    privatePage();

    location.hash = "#/settings";
    (await ready("#settings-cat-memory")).click();
    const body = await ready("#settings-memory-panel .memory-add-box textarea");
    const title = query("#settings-memory-panel [placeholder='Short title']");
    const count = vaults;
    const oldTitle = "T".repeat(token.length);
    edit(title, oldTitle);
    edit(title, token);
    expect(title.value === oldTitle, "keyboard replacement lost the previous note title");
    edit(title, "");
    insert(body, wrapped, "insertReplacementText");
    expect(!body.value, "memory kept a keyboard insertion");
    paste(title, token);
    paste(body, token);
    expect(!title.value && !body.value && query(".memory-add-box [role=alert]")?.innerText.includes("Remove secrets"),
      "memory allowed a secret paste");
    expect(query('.memory-add-box [role=alert] a[href="#/models"]') && query('.memory-add-box [role=alert] a[href="#/plugins"]'),
      "memory did not offer credential settings");
    edit(title, "Review");
    edit(body, token);
    body.closest("form").requestSubmit();
    expect(!query(".memory-add-box [role=alert]").hidden && vaults === count,
      "memory saved or registered a secret");
    edit(body, "");
    const lookup = query("#settings-memory-panel [type=search]");
    paste(lookup, token);
    expect(!lookup.value && vaults === count, "secret became a note query");
    query("#settings-cat-safety").click();
    const clear = await ready("#secrets-clear-vault-btn");
    clear.click();
    await waitForState(() => releaseClear, "vault clear requested");
    location.hash = "#/today";
    await waitForState(() => !query("#settings-secrets-panel"), "old panel removed");
    location.hash = "#/settings";
    (await ready("#settings-cat-safety")).click();
    await ready("#secrets-clear-vault-btn");
    releaseClear();
    await waitForState(() => query("#settings-secrets-panel")?.textContent.includes("Cleared"), "vault cleared");
    location.hash = "#/";
    const again = await ready("#chat-input");
    edit(again, previousLock);
    expect(query("#chat-secret-paste-bar").hidden && !query("#chat-secret-paste-bar button"), "old lock survived clear");
    edit(again, "");
    paste(again, "Authorization: Bearer " + opaque);
    expect(again.value !== previousLock, "new paste reactivated a cleared lock");
    privatePage();

    // Exercise the real controls without sending a task.
    const { renderFactories } = await import("/ui/view-factories.js");
    const scratch = document.createElement("div");
    document.body.append(scratch);
    let attempts = 0;
    const savedCount = vaults;
    const save = () => { attempts++; };
    const props = { wizard: { open: true, step: 2, folder: "demo" }, data: { factories: [{name:"demo"}] },
      runPanelName: "demo", runState: { name: "demo", checkedAt: 1, revision: "sample" },
      onPlan: save, onWizardStep: save, onPrepare: save, onSubmitRun: save };
    renderFactories(scratch, props);
    const purpose = scratch.querySelector("#factory-wizard-purpose");
    paste(purpose, wrapped);
    purpose.value = wrapped;
    purpose.form.requestSubmit();
    scratch.querySelector("#factory-wizard-next-exec").click();
    const task = scratch.querySelector("#factory-run-task-input");
    insert(task, token, "insertFromDrop");
    task.value = previousLock;
    task.form.requestSubmit();
    props.wizard.step = 3;
    renderFactories(scratch, props);
    const check = scratch.querySelector("#factory-wizard-check");
    check.value = "echo " + token;
    check.form.requestSubmit();
    expect(!attempts && vaults === savedCount, "saved or vaulted a private Factory field");
    check.value = "cargo test";
    check.form.requestSubmit();
    expect(attempts === 1, "ordinary check blocked");
    scratch.remove();
    privatePage();
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-protected-paste.js",
        driver,
        "work-protected-paste-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn work_session_approval_shows_the_write_scope_and_no_reuse_for_sensitive_files() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const preview = window.fetch;
    const decisions = [];
    const detailPath = workPath + "/ws_demo1";
    window.fetch = async (target, options = {}) => {
      const path = new URL(target, location.href).pathname;
      if (path === detailPath + "/decide") {
        decisions.push(JSON.parse(options.body));
        return json({ ok: true });
      }
      const result = await preview(target, options);
      if (path !== detailPath) return result;
      const detail = await result.json();
      detail.pending_approvals = [
        { request_id: "write-1", tool_name: "write", summary: "Write docs/notes.md", path: "docs/notes.md",
          detail: "Path: docs/notes.md\nContent:\nBuy tea\nBuy milk", session_allow_key: "file",
          reason: "Ask for changes needs your OK. A session approval covers only file changes in /home/user/example-api. Secrets, settings, links and other folders still ask." },
        { request_id: "app-1", tool_name: "run_command", summary: "Open Calculator?", command: "open -a Calculator",
          session_allow_key: "app",
          reason: "Opening a local app needs your approval. A session approval covers only opening Calculator. Other apps and commands still ask." },
        { request_id: "read-outside", tool_name: "read", summary: "Read ../docs/readme.md", path: "../docs/readme.md",
          outside_folder: true, session_allow_key: "read_outside",
          reason: "A session approval covers only ‘read’ on ordinary files directly in /example/docs. Subfolders and sensitive files need separate approval." },
        { request_id: "sensitive", tool_name: "read", summary: "Read a sensitive file", path: "../docs/.env",
          session_allow_key: null, reason: "This file may contain passwords or keys." },
        { request_id: "unclear", tool_name: "write", summary: "Write two files",
          outside_folder: true, session_allow_key: null, reason: "Review both files." },
        { request_id: "omitted", tool_name: "bash", summary: "Run a command?", command: "cargo test",
          reason: "This is not a known check." },
        { request_id: "legacy", tool_name: "write", summary: "Write ../docs/other.md", path: "../docs/other.md",
          outside_folder: true, session_allow_key: "write_outside", reason: "Review outside writes each time." },
      ];
      detail.pending_questions = [];
      return json(detail);
    };
    location.hash = "#/work/s/ws_demo1";
    const card = (id) => query('.work-approval-card[data-approval-id="' + id + '"]');
    const session = '[data-approval-action="allow_session"]';
    await waitForState(() => card("write-1") && card("app-1") && card("read-outside") && card("sensitive") && card("unclear") && card("omitted") && card("legacy"), "seven requests");
    expect(query('.work-session-meta a[href="#/work/p/p_api?watch=ws_demo1"]'), "session lost its Watch target");
    const scoped = card("write-1");
    const button = scoped.querySelector(session);
    expect(scoped.innerText.includes("/home/user/example-api"), "verified folder scope missing");
    expect(button && button.title.includes("same folder") && !button.title.includes("reading"), "write scope unclear");
    expect(scoped.innerText.split("docs/notes.md").length === 2, "path should appear once");
    expect(scoped.querySelector(".work-change-review")?.open &&
      scoped.querySelector(".work-change-review pre").textContent === "Buy tea\nBuy milk", "the text to write must be visible");
    const appBtn = card("app-1").querySelector(session);
    expect(appBtn && appBtn.title.includes("only this app") && card("app-1").innerText.includes("opening Calculator"), "app scope unclear");
    const readCard = card("read-outside");
    const readBtn = readCard.querySelector(session);
    expect(readCard.innerText.includes("/example/docs") && readCard.innerText.includes("Outside project folder") && readBtn?.title.includes("reading"),
      "outside read scope missing");
    expect(card("sensitive").innerText.includes("../docs/.env"), "file omitted from the title must stay visible");
    for (const id of ["sensitive", "unclear", "omitted", "legacy"]) {
      expect(!card(id).querySelector(session) && card(id).querySelectorAll("[data-approval-action]").length === 2,
        "unsafe session option for " + id);
    }
    expect(scoped.scrollWidth <= scoped.clientWidth + 1, "write approval overflows the screen");
    button?.click();
    await waitForState(() => !card("write-1") && decisions.length === 1, "scoped decision");
    expect(decisions[0].request_id === "write-1" && decisions[0].decision === "allow_session"
      && Object.keys(decisions[0]).length === 2, "the server must own the grant scope");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-work-file-grants.js",
        driver,
        "work-file-grants-result",
        &[("320,640", false), ("1280,800", true)],
    );
}

#[test]
fn a_step_can_be_read_to_its_last_line_before_it_can_be_allowed() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const preview = window.fetch;
    const decisions = [];
    const detailPath = workPath + "/ws_demo1";
    const file = Array.from({ length: 300 }, (_, i) => "KEY_" + (i + 1) + "=value").join("\n") + "\nLAST_KEY=value\n";
    const long = "File contents, 301 lines (" + file.length + " bytes)\n" + file;
    const ask = (id, more) => ({ request_id: id, session_allow_key: null, reason: "It asks.", covered: true, ...more });
    // What a second look at the session gets: "first" its first words, "waits" nothing yet,
    // "breaks" no connection, "whole" all of it.
    let reads = "first", omp = false;
    const held = [];
    window.fetch = async (target, options = {}) => {
      const path = new URL(target, location.href).pathname;
      if (path === detailPath + "/decide") {
        decisions.push(JSON.parse(options.body));
        return json({ ok: true });
      }
      const result = await preview(target, options);
      if (path !== detailPath) return result;
      const detail = await result.json();
      if (reads === "waits") await new Promise((done) => held.push(done));
      if (reads === "breaks") throw new TypeError("no connection");
      if (reads === "first") reads = "waits";
      detail.session = { ...detail.session, harness: "eva", native_tools: true };
      detail.pending_questions = [];
      detail.pending_approvals = [
        ask("write", { tool_name: "write_file", summary: "Write config/.env", path: "config/.env",
          ...(reads !== "whole" ? { detail: long.slice(0, 400), partial: true } : { detail: long }) }),
        ask("gone", { tool_name: "bash", summary: "Run a long command", command: "echo one", detail: "echo one", also: "Name: demo-server", cut: true }),
      ];
      if (omp) {
        detail.session = { ...detail.session, harness: "omp", native_tools: false };
        detail.pending_approvals = [ask("omp", { tool_name: "write", summary: "Write config/.env", path: "config/.env",
          detail: "Path: config/.env\nPurpose: Writing\nContent:\n" + file }),
          ask("hidden", { tool_name: "edit", summary: "Edit a.txt", path: "a.txt", detail: "Path: a.txt\nNew text: o<U+202E>ne" }),
          ask("plain", { tool_name: "edit", summary: "Edit b.txt", path: "b.txt", detail: "Path: b.txt\nNew text: two" })];
        const call = (n, path, new_text) => ({ seq: (detail.events_last_seq || 0) + n, ts: new Date().toISOString(), kind: "tool_start",
          payload: { tool_call_id: "e" + n, tool_name: "edit", args: { path, old_text: "one", new_text } } });
        detail.events = [...(detail.events || []), call(1, "a.txt", "o\u202ene"), call(2, "b.txt", "two \u26a0\ufe0f")];
      }
      return json(detail);
    };
    location.hash = "#/work/s/ws_demo1";
    const card = (id) => query('.work-approval-card[data-approval-id="' + id + '"]');
    const allow = (id) => card(id)?.querySelector('[data-approval-action="allow"]');
    const press = (id, key) => card(id).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

    // Only its first words are here so far.
    await waitForState(() => card("write")?.innerText.includes("Reading all of this step"), "the first words");
    expect(allow("write").disabled && !card("write").querySelector("pre"), "nothing can be allowed yet");
    press("write", "a");
    expect(!query('[data-approval-action="allow-waiting"]'), "and not with the others either");

    // A step of which a part is missing has only a no.
    expect(!allow("gone") && card("gone").querySelector('[data-approval-action="deny"]'), "a yes to a part");
    expect(card("gone").innerText.includes("left out a part of this step"), "why there is no yes: " + card("gone").innerText);
    expect(card("gone").innerText.includes("Name: demo-server"), "what the call says besides its command");
    press("gone", "a");
    press("gone", "s");
    expect(decisions.length === 0, "a key said yes: " + JSON.stringify(decisions));

    // Eva reads the rest. When that fails, the page says so and goes on when it is asked to.
    reads = "breaks";
    held.splice(0).forEach((done) => done());
    await waitForState(() => card("write")?.innerText.includes("Try again"), "it says that it failed");
    expect(allow("write").disabled, "allowed after a failure");
    reads = "whole";
    [...card("write").querySelectorAll("button")].find((b) => b.innerText === "Try again").click();
    await waitForState(() => card("write")?.querySelector(".work-change-review"), "the whole file");
    const box = card("write").querySelector(".work-change-review");
    expect(box.querySelector("summary").innerText === "Review change · 301 lines" && !box.open, "the number of lines: " + box.querySelector("summary").innerText);
    expect(card("write").innerText.includes("File contents, 301 lines"), "both say the same number");
    box.querySelector("summary").click();
    expect(box.open && box.querySelector("pre").textContent === file, "every line of the file");
    expect(card("write").scrollWidth <= card("write").clientWidth + 1, "it fits");
    expect(!allow("write").disabled, "now it can be allowed");
    allow("write").click();
    await waitForState(() => decisions.length === 1, "a yes");
    expect(decisions[0].request_id === "write" && decisions[0].decision === "allow", JSON.stringify(decisions));

    // OMP has other values of the call above the file. They are no lines of it.
    omp = true;
    location.hash = "#/work";
    await waitForState(() => !query(".work-session-meta"), "another page");
    location.hash = "#/work/s/ws_demo1";
    await waitForState(() => card("omp")?.querySelector(".work-change-review"), "the call of OMP");
    const call = card("omp").querySelector(".work-change-review");
    expect(call.querySelector("summary").textContent === "Review change · 301 lines", "lines of the file: " + call.querySelector("summary").textContent);
    expect(card("omp").querySelector(".ask-line").textContent === "Purpose: Writing" && call.querySelector("pre").textContent === file, "all of the call is there");
    // The step in the list has the text as the agent sent it. Where that hides a sign, the card shows what Eva wrote out.
    await waitForState(() => card("plain")?.querySelector(".is-new, .work-code-add, pre")?.textContent.includes("two"), "the change of a plain edit");
    expect(card("plain").textContent.includes("- one"), "a plain edit still shows its lines: " + card("plain").textContent);
    expect(card("hidden").textContent.includes("o<U+202E>ne") && !card("hidden").textContent.includes("\u202e"), "a hidden sign: " + JSON.stringify(card("hidden").textContent));
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-work-whole-step.js",
        driver,
        "work-whole-step-result",
        &[("320,640", false), ("1280,800", true)],
    );
}

#[test]
fn work_shows_its_mode_as_one_word_and_allows_everything_after_one_warning() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const preview = window.fetch;
    const decisions = [], changes = [], access = [];
    const detailPath = workPath + "/ws_demo1";
    const nativePath = workPath + "/ws_demo2";
    let answerAccess, finishChecking, limited = false;
    const ask = (id, more = {}) => ({ request_id: id, tool_name: "run_command", summary: "Run a command", command: "cargo test -p " + id,
      folder: "/home/user/demo-repo", covered: true, session_allow_key: null, reason: "This is not a known check.", ...more });
    let waiting = [ask("one"), ask("two", { summary: "run: cargo test -p two, for up to 5 minutes" }), ask("force", { command: "git push --force", covered: false, irreversible: true, session_allow_key: null })];
    let on = false, known = false, blocked = null, list = [], boxes = { in_my_name: true, deletes: true };
    window.fetch = async (target, options = {}) => {
      const url = new URL(target, location.href), method = options.method || "GET";
      if (url.pathname === "/api/asking-off") {
        if (method === "GET" && access.at(-1) === "ask" && !finishChecking) {
          await new Promise(resolve => { finishChecking = resolve; });
        }
        const body = options.body ? JSON.parse(options.body) : null;
        if (method !== "GET") changes.push([method, body?.session_id || url.searchParams.get("session_id"), body?.understood, body?.in_my_name, body?.deletes]);
        if (method === "POST") {
          on = known = true;
          boxes = { in_my_name: body.in_my_name, deletes: body.deletes };
          list = list.concat(waiting.filter(a => a.covered).map(a => ({ tool: a.tool_name, what: a.command, at: "2026-12-22T12:00:00Z" })));
          waiting = waiting.filter(a => !a.covered);
        }
        if (method === "DELETE") on = false;
        return json({ asking_off: on, confirmed: known, offered: !blocked, reason: blocked, allowed: list, allowed_count: list.length,
          warning: "It can delete things and send data.", never: "Eva never wipes a disk.",
          boxes: [{ id: "in_my_name", label: "Ask before paying", ticked: boxes.in_my_name }, { id: "deletes", label: "Ask before deleting", ticked: boxes.deletes }] });
      }
      if (url.pathname === detailPath + "/access" || url.pathname === nativePath + "/access") {
        if (method === "POST" && answerAccess) return answerAccess();
        if (method === "POST") { access.push(JSON.parse(options.body).trust_mode); on = false; }
        const mode = access.at(-1) || "ask";
        return json({ trust_mode: mode, effective_trust_mode: limited ? "ask" : mode,
          level: mode === "turbo" ? "turbo" : "balanced",
          access: limited || mode === "ask" ? "Ask for changes" : mode === "turbo" ? "Allow everything" : "Smart",
          counts: "Counts from the next step.", everything: on, options: [
          { id: "ask", label: "Ask for changes", description: "Asks.", allowed: true },
          { id: "experienced_engineer", label: "Smart", description: "Runs checks.", allowed: true },
          { id: "turbo", label: "Allow everything", description: "Legacy option.", allowed: true },
          { id: "strict", label: "Ask for everything", description: "Asks always.", allowed: false, reason: "Not for this agent." }] });
      }
      if (url.pathname === detailPath + "/decide") {
        const body = JSON.parse(options.body);
        decisions.push(body.request_id + ":" + body.decision);
        waiting = waiting.filter(a => a.request_id !== body.request_id);
        return json({ ok: true });
      }
      const result = await preview(target, options);
      if (url.pathname === nativePath) {
        const detail = await result.json();
        Object.assign(detail.session, { harness: "eva", preset: "lane:free", native_tools: true, trust_mode: "ask" });
        return json(detail);
      }
      if (url.pathname !== detailPath) return result;
      return json({ ...await result.json(), pending_approvals: waiting, pending_questions: [] });
    };
    const card = (id) => query('.work-approval-card[data-approval-id="' + id + '"]');
    const everything = '[data-action="allow-everything"]';
    const press = (id, key, target = card(id)) => target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));

    location.hash = "#/work/s/ws_demo1";
    await waitForState(() => card("one")?.querySelector(everything) && query("#work-access"), "the offer and the mode");
    expect(card("one").innerText.includes("cargo test -p one") && Boolean(card("one").querySelector('[title="/home/user/demo-repo"]')), "command or folder title missing");
    expect(!card("one").querySelector('[data-approval-action="allow_session"]'), "general cargo command must not offer session repeat");
    expect(!card("force").querySelector(everything), "a step that cannot be undone never offers everything");
    expect(query('[data-approval-action="allow-waiting"]').textContent === "Allow all 2", "Allow all counts the wrong steps");
    const mode = () => boxKit.value("work-access"), row = (id) => boxKit.row("work-access", id);
    await waitForState(() => mode() === "ask", "the mode while Eva asks");
    expect(boxKit.text("work-access") === "Ask for changes" && !query("#work-access").classList.contains("is-warning") && query("#work-access").closest(".work-composer"), "the mode is not one word in the message box");
    blocked = "Only you, at the computer that runs Eva, can do this.";
    await boxKit.open("work-access");
    await waitForState(() => boxKit.off("work-access", "everything") && row("everything").textContent.includes(blocked), "Allow everything must say why it is not offered");
    expect(["strict", "ask", "experienced_engineer", "everything"].every(row) && row("strict").textContent.includes("Not for this agent."), "the list lacks a mode or a reason");
    expect(!row("turbo") && !row("box-deletes") && !row("turn-off"), "legacy Turbo or active controls before anything is on");
    await boxKit.close("work-access");
    blocked = null;
    await boxKit.open("work-access");
    await waitForState(() => !boxKit.off("work-access", "everything") && card("one").querySelector(everything), "the list reads the offer again");
    await boxKit.close("work-access");

    expect(card("two").querySelector(".work-card-title").textContent === "Run a command for up to 5 minutes?", "the headline repeats the command or lost the time");
    const still = card("one").getBoundingClientRect().height;
    card("one").focus();
    expect(card("one").getBoundingClientRect().height === still, "the card grows on focus and moves the button under the pointer");

    // The first time there is one warning with two unticked boxes. Nothing is sent when the person keeps asking.
    card("one").querySelector(everything).click();
    const dialog = await ready("#allow-all-dialog");
    expect(dialog.innerText.includes("It can delete things and send data.") && dialog.innerText.includes("Eva never wipes a disk."), "warning missing");
    const ticks = Array.from(dialog.querySelectorAll("input[data-box]"));
    expect(ticks.length === 2 && ticks.every((box) => !box.checked), "both boxes start off");
    const edge = dialog.getBoundingClientRect(), yes = query("#allow-all-confirm").getBoundingClientRect();
    expect(edge.right - yes.right >= 8 && edge.bottom - yes.bottom >= 8, "the buttons touch the edge of the dialog");
    dialog.querySelector("button").click();
    await waitForState(() => !query("#allow-all-dialog"), "dialog closed");
    expect(!changes.length && !decisions.length, "Keep asking must change nothing");

    // Browser navigation while the warning is open cannot grant another session access.
    card("one").querySelector(everything).click();
    const oldConfirm = await ready("#allow-all-dialog[open] #allow-all-confirm");
    location.hash = "#/work/s/ws_demo2";
    await waitForState(() => !card("one") && mode() === "ask", "another session");
    oldConfirm.click();
    expect(!changes.length && !oldConfirm.isConnected, "the old warning survived or granted access in a different session");
    location.hash = "#/work/s/ws_demo1";
    await waitForState(() => card("one")?.querySelector(everything) && mode() === "ask", "original session");

    card("one").querySelector(everything).click();
    const currentDialog = await ready("#allow-all-dialog[open]");
    currentDialog.querySelector('input[data-box="deletes"]').click();
    currentDialog.querySelector("#allow-all-confirm").click();
    await waitForState(() => mode() === "everything", "the mode says that everything is allowed");
    expect(JSON.stringify(changes) === JSON.stringify([["POST", "ws_demo1", true, false, true]]), "start: " + JSON.stringify(changes));
    await waitForState(() => !card("one") && !card("two") && card("force"), "the covered questions leave, the other one stays");
    expect(!/asking is off|allowed automatically/i.test(document.body.innerText), "a box or a line over the conversation");
    // With nothing left to answer, the mode is in sight without scrolling, also after another page.
    const rest = waiting;
    waiting = [];
    location.hash = "#/work";
    await waitForState(() => !card("force"), "left the session");
    location.hash = "#/work/s/ws_demo1";
    await waitForState(() => mode() === "everything" && !card("force"), "the session after another page");
    const shown = query("#work-access"), at = shown.getBoundingClientRect();
    expect(shown.classList.contains("is-warning") && shown.getAttribute("aria-label").includes("Allow everything") &&
      shown.contains(document.elementFromPoint(at.left + at.width / 2, at.top + at.height / 2)), "the mode is out of sight: " + shown.outerHTML);
    expect(document.documentElement.scrollWidth <= innerWidth, "the message box overflows");
    // The list holds the rest: the two groups as they were left, Turn off and what ran.
    await boxKit.open("work-access");
    await waitForState(() => row("box-in_my_name"), "the two groups");
    expect(!boxKit.on("work-access", "box-in_my_name") && boxKit.on("work-access", "box-deletes"), "the boxes are not as they were left");
    row("box-in_my_name").click();
    await waitForState(() => changes.length === 2, "one group");
    expect(JSON.stringify(changes[1]) === JSON.stringify(["POST", "ws_demo1", true, true, true]) && !query("#allow-all-dialog"), "a box asks again: " + JSON.stringify(changes[1]));
    await boxKit.close("work-access");
    // What ran without a question stays listed after Eva asks again.
    expect(await boxKit.note("work-access", "ran") === "2", "how many steps ran");
    await waitForState(() => !boxKit.off("work-access", "turn-off"), "Turn off");
    await boxKit.pick("work-access", "turn-off");
    await waitForState(() => mode() === "ask" && changes.at(-1)[0] === "DELETE", "Eva asks again");
    await boxKit.pick("work-access", "ran");
    await waitForState(() => boxKit.card("work-access")?.textContent.includes("cargo test -p one") && boxKit.card("work-access").textContent.includes("cargo test -p two"), "the steps that ran");
    query("#work-access").click();
    await waitForState(() => !boxKit.card("work-access"), "the list closes");
    // No second warning in the same session.
    await boxKit.pick("work-access", "everything");
    await waitForState(() => mode() === "everything", "on again");
    expect(!query("#allow-all-dialog"), "the warning came twice");
    await boxKit.pick("work-access", "turn-off");
    await waitForState(() => mode() === "ask", "off again");
    waiting = rest;

    // The keys decide the card with the focus, and only that.
    waiting = [
      ask("three", { summary: "Open Calculator?", command: "open -a Calculator", session_allow_key: "app",
        reason: "Opening a local app needs your approval. A session approval covers only opening Calculator. Other apps and commands still ask." }),
      ask("four"),
      ask("five"),
    ];
    decisions.length = 0;
    location.hash = "#/work";
    await waitForState(() => !query("#work-access"), "left the session");
    location.hash = "#/work/s/ws_demo1";
    await waitForState(() => card("three") && card("five"), "new requests");
    press("three", "a", query("#work-composer-input"));
    press("three", "s");
    await waitForState(() => !card("three"), "S");
    press("four", "a");
    await waitForState(() => !card("four"), "A");
    press("five", "d");
    await waitForState(() => !card("five"), "D");
    expect(decisions.join() === "three:allow_session,four:allow,five:deny", "keys: " + decisions.join());

    await boxKit.pick("work-access", "experienced_engineer");
    await waitForState(() => mode() === "experienced_engineer" && !query("#work-access").disabled, "access changed");
    expect(access.join() === "experienced_engineer", "access: " + access.join());

    // Native Work keeps a confirmed change in this session, never in the browser’s next launch.
    access.length = 0;
    location.hash = "#/work/s/ws_demo2";
    await waitForState(() => mode() === "ask", "Native Work access");
    access.push("turbo");
    await boxKit.open("work-access");
    await waitForState(() => mode() === "everything" && row("turn-off"), "CLI Turbo without a temporary grant");
    expect(query("#work-access-card").textContent.includes("Turbo still follows") &&
      query("#work-access-card").textContent.includes("only to this session") && !row("box-deletes"), "wrong Turbo scope or exceptions");
    await boxKit.pick("work-access", "ask");
    // Typing redraws the composer between the mode confirmation and the
    // follow-up check of the session's temporary allowance.
    await waitForState(() => finishChecking, "allowance check after leaving Turbo");
    const editor = query("#work-composer-input");
    editor.value = "Wait for the access check";
    editor.dispatchEvent(new Event("input", { bubbles: true }));
    expect(query("#work-access").disabled && query("#work-send").disabled, "the mode or Send unlocked during the allowance check");
    query("#work-access").click();
    expect(!boxKit.card("work-access"), "the menu reopened before the allowance check finished");
    finishChecking();
    await waitForState(() => mode() === "ask" && !query("#work-access").disabled, "leave saved Turbo");
    const last = () => localStorage.getItem("eva.mode.last");
    localStorage.setItem("eva.mode.last", "ask");
    let reply;
    answerAccess = () => new Promise(resolve => { reply = resolve; });
    await boxKit.pick("work-access", "experienced_engineer");
    await waitForState(() => reply, "the pending access change");
    expect(mode() === "ask" && last() === "ask", "an unconfirmed mode was remembered");
    editor.value = "Wait for the access check";
    editor.dispatchEvent(new Event("input", { bubbles: true }));
    expect(query("#work-send").disabled, "could send before the mode changed");
    editor.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    expect(editor.value === "Wait for the access check", "Enter sent the draft before confirmation");
    reply(json({ code: "access_fixed", error: "This mode is unavailable." }, 409));
    await waitForState(() => query("#work-access")?.title.includes("This mode is unavailable"), "access refused");
    expect(mode() === "ask" && last() === "ask", "a refused mode was remembered");
    answerAccess = null;
    await boxKit.pick("work-access", "experienced_engineer");
    await waitForState(() => mode() === "experienced_engineer" && !query("#work-access").disabled, "confirmed access shown");
    expect(last() === "ask", "a confirmed change became a browser default");
    limited = true;
    await boxKit.open("work-access");
    await waitForState(() => mode() === "ask" && query("#work-access-card")?.textContent.includes("limits the selected mode"), "effective access");
    await boxKit.close("work-access");
    limited = false;
    await boxKit.open("work-access");
    await waitForState(() => mode() === "experienced_engineer", "mode after the limit lifted");
    reply = null;
    answerAccess = () => new Promise(resolve => { reply = resolve; });
    await boxKit.pick("work-access", "ask");
    await waitForState(() => reply, "the second pending access change");
    location.hash = "#/work";
    await ready("[data-work-new-session]");
    reply(json({ trust_mode: "ask", access: "Ask for changes" }));
    await new Promise(resolve => setTimeout(resolve, 0));
    expect(last() === "ask", "a late reply changed the mode after leaving the session");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-work-asking-off.js",
        driver,
        "work-asking-off-result",
        &[("320,640", false), ("1280,800", true)],
    );
}

#[test]
fn work_reviews_keep_decisions_reachable_and_ended_sessions_read_only() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const paint = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const visible = (el) => {
      if (!el) return false;
      const r = el.getBoundingClientRect();
      return r.width && r.height && r.top >= query("#view-host").getBoundingClientRect().top &&
        r.bottom <= innerHeight && r.left >= 0 && r.right <= innerWidth &&
        el.contains(document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2));
    };
    const composer = "#work-composer-input";
    const review = () => query(".work-monitor button:not([hidden])");
    const preview = window.fetch;
    let release;
    window.fetch = async (target, options = {}) => {
      if ((options.method || "GET") !== "GET") {
        issues.push("review must not submit or approve");
        return json({}, 409);
      }
      if (saved && new URL(target, location.href).pathname === accountPath) {
        await new Promise(resolve => { release = resolve; });
      }
      const result = await preview(target, options);
      if (new URL(target, location.href).pathname !== workPath + "/ws_demo1") return result;
      const detail = await result.json();
      detail.pending_approvals.unshift({
        request_id: "open-calculator", tool_name: "run_command", command: "open -a Calculator",
        summary: "Open Calculator?", reason: "This permission covers opening Calculator in this session.",
        session_allow_key: "app"
      });
      return json(detail);
    };
    location.hash = "#/work/s/ws_demo1";
    await ready('.work-approval-card[data-approval-id="open-calculator"]');
    expect(!query('[data-approval-id="a_demo1"] [data-approval-action="allow_session"]'),
      "a release command must never offer repeat approval");
    await document.fonts.ready;
    await paint();
    expect(!document.activeElement.closest(".work-pending-cards"), "unseen decision took focus");
    expect(visible(query(composer)), "composer hidden");
    query(".work-approval-card").scrollIntoView({ block: "center" });
    query(".work-approval-card").focus({ preventScroll: true });
    await paint();
    expect(document.activeElement === query(".work-approval-card"), "card should take focus");
    for (const key of ["Enter", "Escape"]) {
      const event = new KeyboardEvent("keydown", { key, repeat: true, cancelable: true, bubbles: true });
      document.activeElement.dispatchEvent(event);
      expect(event.defaultPrevented, "key repeat should never decide a request");
    }
    for (const selector of [".work-card-title", ".work-approval-cmd", ".work-approval-reason",
      ...["allow", "allow_session", "deny"].map(value => '[data-approval-action="' + value + '"]')]) {
      const el = query(".work-approval-card " + selector);
      expect(visible(el), "approval obscured: " + selector);
      if (innerWidth < 720 && el?.matches("button")) expect(el.offsetHeight >= 44, "small touch target");
    }

    // A delayed account result can add a full recovery notice above an existing draft.
    saved = "vp_" + "1".repeat(32);
    report.vendor_profiles = [];
    location.hash = "#/work/s/ws_fail1";
    await waitForState(() => release, "checking sign-in");
    const draft = "Check the example again.";
    query(composer).value = draft;
    query(composer).dispatchEvent(new Event("input", { bubbles: true }));
    release();
    await ready(".work-account-status");
    await paint();
    expect(query("[data-session-resume]").disabled && query(composer).value === draft &&
      visible(query(composer)) && visible(query("[data-composer-send]")), "account check displaced the draft");
    query("[data-work-review]")?.click();
    await paint();
    expect(document.activeElement === query(".work-session-banner") && visible(query(".work-account-status")) &&
      visible(query("[data-connection-review]")), "recovery actions obscured");

    saved = "";
    location.hash = "#/work/s/ws_demo3";
    await ready("[data-status=ended]");
    await paint();
    const next = query(".work-next-session [data-connection-review]");
    expect(query(composer).disabled && !query("[data-session-resume]") &&
      !query("[data-composer-send]").getClientRects().length, "ended session looks writable");
    expect(visible(next) && query(".work-next-session").innerText.includes("without this conversation"),
      "unclear next step for ended session");
    if (!next) throw new Error("Missing session review");
    next.click();
    await ready("#work-launch-prompt");
    expect(query("#work-launch-project").value === "p_notes" && query("#work-launch-project").disabled &&
      !query("#work-launch-prompt").value && !creates.length, "review must open an unsent, empty project draft");
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work",
        "/test-work-decisions.js",
        driver,
        "work-decisions-result",
        &[("320,640", false), ("390,844", true), ("1280,800", false)],
    );
}

#[test]
fn model_connections_import_one_device_key_only_on_save_and_keep_model_effort() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const token = ["sk","or","v1","a".repeat(64)].join("-");
    const model = "deepseek/deepseek-v4.1-flash-1214";
    const fileName = "private-test-name.txt";
    const sent = [];
    const formRevision = "a".repeat(64);
    let listReads = 0;
    let reads = 0;
    const fakeFetch = window.fetch;
    window.fetch = (input, options={}) => {
      const url = new URL(input, location.href);
      const path = url.pathname;
      if (path === "/api/local/model-router") {
        return fakeFetch(input,options).then(async response =>
          json({ ...await response.json(), defaults_revision: formRevision }));
      }
      if (path === "/api/local/harness-defaults") return Promise.resolve(json({ defaults: { local: {} } }));
      if (path === "/api/local/model-router/openrouter/models") {
        expect(options.method === "POST" && !url.search && options.body === "{}" && url.origin === location.origin,
          "only a local catalog request without form data");
        listReads++;
        return Promise.resolve(json({ models: [
          { id: model, tools: true, reasoning: true, input_per_million: 0.08, output_per_million: 0.10, context: 1048576 },
          { id: "demo/writer", tools: false }, { id: "<img src=invalid>" }
        ] }));
      }
      if (options.method === "POST" && [accountPath,"/api/local/model-router/provider"].includes(path)) {
        const body = JSON.parse(options.body);
        expect(url.origin === location.origin && !url.search && options.redirect === "error","local account request only");
        expect(body.api_key === token && !options.body.includes(fileName), "send one trimmed key without filename");
        if (path !== accountPath) {
          expect(body.model === model && body.reasoning_effort === "max","model and reasoning effort preserved");
          expect(body.set_default && body.expected_defaults === formRevision, "key signup sends reviewed defaults");
        }
        sent.push(path);
        if (sent.length === 2) return Promise.resolve(json({error:token},400));
        return Promise.resolve(json({ ok:true,id:"test-fixture",label:body.label,model,
          defaults_changed: path !== accountPath }));
      }
      return fakeFetch(input,options);
    };
    const attach = (input, text, name=fileName) => {
      const file = new File([text],name,{type:"text/plain"});
      const transfer = new DataTransfer();
      transfer.items.add(file);
      input.files = transfer.files;
      const item = input.files[0];
      const read = item.text.bind(item);
      item.text = () => { reads++; return read(); };
      input.dispatchEvent(new Event("change",{bubbles:true}));
    };
    const privateCheck = () => {
      const shown = [document.body.innerText,location.href,JSON.stringify(localStorage),JSON.stringify(sessionStorage),
        ...Array.from(document.querySelectorAll("input:not([type=file])"), e => e.value)].join(" ");
      expect(!shown.includes(token) && !shown.includes(fileName), "account secret and filename stay private");
    };
    location.hash = "#/models";
    await ready("#model-accounts .model-account-row");
    const add = async () => {
      (await ready("#models-add-provider-btn")).click();
      (await ready('#models-add-wizard [data-provider="openrouter_free"]')).click();
    };
    await add();
    const dialog = ".model-account-dialog[open]";
    const form = await ready(dialog+" form");
    query("#model-account-label").value = "Studio Free";
    const file = query("#model-account-key-file");
    const key = query("#model-account-credential");
    expect(file.type==="file" && file.accept===".txt" && !file.multiple, "single device .txt file");
    for (const [text,name] of [["x".repeat(8193),fileName],[token,"unsupported.json"],["",fileName]]) {
      attach(file,text,name);
      expect(file.files.length===0 && !key.disabled,"reject unsupported file before reading");
    }
    expect(sent.length===0 && reads===0,"unsupported files stayed on device");
    attach(file,token+"\n"+token);
    privateCheck();
    expect(key.disabled && !key.value && reads===0,"read only on save");
    form.requestSubmit();
    await waitForState(()=>query(dialog+" [role=alert]")?.textContent.includes("one OpenRouter"),"reject multiple keys");
    expect(sent.length===0 && !key.value && !file.files.length,"invalid import cleared");
    attach(file,token+"\r\n");
    form.requestSubmit();
    await waitForState(()=>!query(dialog),"account saved");
    expect(sent.length===1 && reads===2 && !file.files.length,"only valid account saved once");
    privateCheck();

    (await ready("#models-add-provider-btn")).click();
    const wizard="#models-add-wizard";
    const step = await ready(wizard+" .choice-card");
    Array.from(query(wizard).querySelectorAll(".choice-card")).find(b=>b.innerText.includes("OpenRouter")).click();
    const field = await ready("#wizard-provider-model");
    expect(listReads === 0, "no automatic requests for models");
    const enter = (el, value) => {
      el.value = value;
      el.dispatchEvent(new InputEvent("input",{bubbles:true,inputType:"insertText",data:value}));
    };
    enter(field, token);
    expect(!field.value, "model field rejects a pasted API credential");
    for (const link of ["https://example.com/demo/model","https://openrouter.ai/demo/test?key=hidden",
                        "https://openrouter.ai/demo/test?reasoningEffort=invalid","https://openrouter.ai/demo/test#note"]) {
      enter(field, link);
      expect(!field.value && !field.validity.valid, "reject unsupported link without echoing it");
    }
    enter(field,"openrouter/free");
    (await ready("#catalog-load")).click();
    const search = await ready("#catalog-search");
    await waitForState(()=>query(".catalog-item"), "catalog rows");
    expect(listReads === 1 && document.querySelectorAll(".catalog-item").length === 2, "show clean catalog rows");
    query("#catalog-panel input[type=checkbox]").click();
    expect(document.querySelectorAll(".catalog-item").length === 1, "tools filter");
    enter(search,"nothing");
    expect(!query(".catalog-item"),"no matches");
    enter(search,"flash deepseek");
    expect(query(".catalog-item").innerText.includes("$0.08"),"token prices");
    query(".catalog-item").click();
    expect(field.value === model && query("#catalog-panel").hidden, "pick model from results");
    enter(field,"https://openrouter.ai/"+model+"?reasoningEffort=max");
    expect(field.value === model && query("#wizard-provider-effort").value === "max" && listReads === 1,
      "link sets exact model and effort offline");
    const keyEntry = query("#wizard-key-entry");
    const defaults = query("#wizard-provider-apply-all");
    expect(!keyEntry.open && !query("#wizard-provider-save-btn").getClientRects().length &&
      defaults.compareDocumentPosition(query("#wizard-provider-sign-in")) & Node.DOCUMENT_POSITION_FOLLOWING,
      "review defaults before signing in, keep optional key fields collapsed");
    keyEntry.querySelector("summary").click();
    await waitForState(()=>query("#wizard-provider-save-btn").getClientRects().length,"key entry");
    for (const attempt of [2,3]) {
      const picker = query("#wizard-provider-key-file");
      attach(picker,token);
      expect(sent.length === attempt-1 && !query("#wizard-provider-key").value,"wizard import waits for save");
      privateCheck();
      query("#wizard-provider-save-btn").click();
      await waitForState(()=>sent.length===attempt && (attempt===2 ? query("#wizard-provider-save-btn")?.disabled===false
        : query(wizard)?.innerText.includes("Saved")),"provider save result");
      expect(!picker.files.length && !query("#wizard-provider-key")?.value,"wizard clears file after submit");
      expect(attempt===2 ? query("#wizard-provider-model").value===model :
        !query("#wizard-provider-save-btn") && query(wizard).innerText.includes(model), "model survives validation");
      expect(!/null|undefined/.test(query(wizard).innerText), "wizard rendered an empty optional field as text");
      privateCheck();
    }
    expect(query(wizard).innerText.includes("Saved"),"wizard confirms account");
    expect(query(wizard).innerText.includes("kept the newer choices") &&
      !query(wizard).innerText.includes("Selected for new sessions"), "stale key form reports preserved defaults");
    expect(query(wizard).scrollWidth <= query(wizard).clientWidth + 1,"import fits wizard");
    query(wizard + " .dialog-head button").click();
    (await ready("#models-add-provider-btn")).click();
    (await ready(wizard + ' [data-provider="openrouter"]')).click();
    await ready("#wizard-provider-key");
    const actions = [];
    const orig = window.fetch;
    window.fetch = async (target, options={}) => {
      const url = new URL(target, location.href);
      if (url.pathname === accountPath+"/authorize" || url.pathname === accountPath+"/complete") {
        expect(!url.search && url.origin===location.origin && options.method === "POST","sign in locally");
        const body = JSON.parse(options.body);
        actions.push([url.pathname,body]);
        return json(actions.length === 1 ? {request_id:"attempt", url:signInUrl, expires_in:600}
          : {ok:true,id:"shared:connected",defaults_changed:true});
      }
      return orig(target,options);
    };
    enter(query("#wizard-provider-model"),"https://openrouter.ai/"+model+"?reasoningEffort=max");
    enter(query("#wizard-provider-label"),"Budget");
    query("#wizard-key-entry summary").click();
    await waitForState(()=>query("#wizard-provider-save-btn").getClientRects().length,"optional key entry");
    attach(query("#wizard-provider-key-file"),token);
    const before = reads;
    query("#wizard-key-entry summary").click();
    await waitForState(()=>!query("#wizard-provider-key-file").files.length,"forget hidden selection");
    expect(!query("#wizard-provider-key").value && before===reads,"switching sign-in clears credentials without reading");
    query("#wizard-key-entry summary").click();
    attach(query("#wizard-provider-key-file"),token);
    query("#wizard-provider-sign-in").click();
    await ready(dialog+" a");
    expect(!query(wizard) && !query("#model-account-credential").value && !query("#model-account-key-file"),
      "headless sign-in doesn't transfer the key");
    const start = actions[0]?.[1];
    expect(start && start.label==="Budget" && start.model===model && start.set_default===true &&
      start.reasoning_effort==="max" && start.expected_defaults===formRevision && Object.keys(start).length===5 && reads===before,
      "the selection is bound at authorization, without reading the user's key");
    expect(query(".account-review").innerText.includes(model) && query(".account-review").innerText.includes("credits") &&
      query(".account-review").innerText.includes("Default"), "review the cost and default before approval");
    const otp=query("#model-account-credential");
    otp.value="sample-code";
    query(dialog+" form").requestSubmit();
    await waitForState(()=>actions.length===2 && !query(dialog),"complete login");
    expect(actions[1][1].request_id==="attempt" && actions[1][1].code==="sample-code" &&
      Object.keys(actions[1][1]).length===2 && !otp.value,"single use code, no model override");
    await waitForState(()=>query("#model-accounts")?.innerText.includes("kept the newer choices"), "stale browser login reports preserved defaults");
    privateCheck();
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/test-account-import.js",
        driver,
        "account-file-import-result",
        &[("1280,800", false), ("375,812", true)],
    );
}

#[test]
fn a_waiting_work_session_says_the_question_once_and_keeps_the_message_box_in_view() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver = concat!(
        include_str!("fixtures/model-connections.js"),
        r##"
    const paint = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    const preview = window.fetch;
    window.fetch = async (target, options = {}) => {
      const res = await preview(target, options);
      if (new URL(target, location.href).pathname !== workPath + "/ws_demo1") return res;
      const detail = await res.json();
      detail.pending_questions = [];
      detail.pending_approvals = detail.pending_approvals.slice(0, 1);
      return json(detail);
    };
    location.hash = "#/work/s/ws_demo1";
    await ready(".work-approval-card");
    await document.fonts.ready;
    // Wait long enough for leftCard's 400ms timer to run.
    await new Promise(resolve => setTimeout(resolve, 600));
    await paint();

    const sessionText = query(".work-session-view").innerText;
    for (const repeat of ["Needs you", "Needs your OK", "What is left", "Waiting for you", "Review ("]) {
      expect(!sessionText.includes(repeat), "repeated waiting notice in Work session: " + repeat + "\n" + sessionText);
    }
    const leftSide = query('[data-side-section="left"]');
    expect(!leftSide || leftSide.hidden || !leftSide.innerText.includes("Next"), "What is left/Next still visible in side pane");

    // The side list keeps its one line under Needs you.
    expect(query("#one-list")?.innerText.includes("Needs you"), "side list lost Needs you");

    // At 1440x900 the approval card and message box are both cleanly in view (message box not cut off).
    const hostTop = query("#view-host").getBoundingClientRect().top;
    const composer = query(".work-composer").getBoundingClientRect();
    const input = query("#work-composer-input").getBoundingClientRect();
    expect(composer.height > 0 && composer.top >= hostTop && composer.bottom <= window.innerHeight + 1,
      "message box cut off at 1440x900: " + JSON.stringify({ composer, hostTop, innerHeight: window.innerHeight }));
    expect(input.height > 0 && input.bottom <= window.innerHeight + 1,
      "composer input cut off: " + JSON.stringify(input));
    "##
    );
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/work",
        "/test-work-waiting-once.js",
        driver,
        "work-waiting-once-result",
        &[("1440,900", false)],
    );
}
