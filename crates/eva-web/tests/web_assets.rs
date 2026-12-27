#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::Command;
use std::thread;

use eva_web::preview::{PreviewScenario, PreviewServer};
use eva_web::docs_shots::{
    DESKTOP_HEIGHT, DESKTOP_WIDTH, DOC_SHOTS, MAX_DOC_IMAGE_BYTES, PHONE_HEIGHT, PHONE_WIDTH,
};
use std::time::{Duration, Instant};

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use serde_json::Value;

fn parse_viewport(viewport: &str) -> (u32, u32) {
    let (w, h) = viewport
        .split_once(',')
        .expect("viewport must be W,H");
    (
        w.trim().parse::<u32>().expect("viewport width"),
        h.trim().parse::<u32>().expect("viewport height"),
    )
}

fn launch_cdp_session(browser_bin: &str) -> CdpSession {
    CdpSession::launch_for_test(browser_bin).expect("launch headless CDP session").0
}

fn spawn_preview_ready(scenario: PreviewScenario) -> eva_web::preview::PreviewHandle {
    let server = PreviewServer::bind_with_scenario("127.0.0.1:0", scenario)
        .expect("bind loopback preview");
    let handle = server.spawn();
    wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("preview server ready");
    handle
}

// Only request-counting tests need the recording proxy. Other scenarios
// should load the real embedded modules and test driver on a single origin,
// with the same keep-alive connections as the ordinary preview.
fn preview_with_driver(
    scenario: PreviewScenario,
    path: &str,
    script: String,
) -> eva_web::preview::PreviewHandle {
    let handle = PreviewServer::bind_with_scenario("127.0.0.1:0", scenario)
        .expect("bind loopback preview")
        .spawn_with_driver(path, script);
    wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("preview server ready");
    handle
}

#[test]
fn startup_retries_one_missing_import_then_waits_for_a_manual_retry() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping startup check. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).unwrap();
    let preview = spawn_preview_ready(PreviewScenario::Default);
    let url = format!("http://{}/#/settings", preview.addr());
    // Drop a dependency, not the top-level script. With a module graph,
    // a single missing child prevents the usual retry button from loading.
    session.send_command("Network.enable", serde_json::json!({}), deadline, "network").unwrap();
    session.send_command(
        "Page.addScriptToEvaluateOnNewDocument",
        serde_json::json!({"source": "if (location.protocol==='http:') sessionStorage.launches=1+Number(sessionStorage.launches||0);"}),
        deadline, "count initial navigations",
    ).unwrap();
    session.send_command(
        "Network.setBlockedURLs", serde_json::json!({"urls": ["*/ui/work-brief.js"]}),
        deadline, "simulate a missing work module",
    ).unwrap();
    session.open_and_wait(
        &url, 390, 844, true,
        "document.getElementById('eva-launch-retry')?.hidden === false",
        "recoverable startup error", DEFAULT_STATE_WAIT_TIMEOUT,
    ).unwrap();
    let counts = session.eval_promise(
        "new Promise(resolve => setTimeout(() => resolve([sessionStorage.launches,location.hash,performance.getEntriesByType('resource').filter(r=>r.name.includes('/api/')).length]), 700))",
        deadline, "stopped after one retry",
    ).unwrap();
    assert_eq!(counts, serde_json::json!(["2", "#/settings", 0]));
    session.send_command(
        "Network.setBlockedURLs", serde_json::json!({"urls": []}),
        deadline, "restore modules",
    ).unwrap();
    session.eval_promise(
        "setTimeout(() => document.getElementById('eva-launch-retry').click(), 0); true",
        deadline, "manual retry",
    ).unwrap();
    session.wait_for_expression(
        "!!document.querySelector('#settings-guide-open')",
        "original route restored", 390, 844, true, deadline, DEFAULT_STATE_WAIT_TIMEOUT,
    ).unwrap();
    let ready = session.eval_promise(
        "[sessionStorage.launches,location.hash,sessionStorage.getItem('eva.launch.retry')]",
        deadline, "marker cleared and destination unchanged",
    ).unwrap();
    assert_eq!(ready, serde_json::json!(["3", "#/settings", null]));
    preview.stop();
}

fn http_request(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> (String, String, String) {
    let mut stream = TcpStream::connect(addr).expect("connect to loopback preview");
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

fn http_put(addr: SocketAddr, path: &str, json_body: &str) -> (String, String, String) {
    http_request(addr, "PUT", path, Some(json_body))
}

fn http_delete(addr: SocketAddr, path: &str) -> (String, String, String) {
    http_request(addr, "DELETE", path, None)
}

#[test]
fn path_function_refuses_traversal_and_bad_paths() {
    assert!(eva_web::asset("").is_some());
    assert!(eva_web::asset("/").is_some());
    assert_eq!(
        eva_web::asset("/").unwrap().bytes,
        eva_web::asset("index.html").unwrap().bytes
    );

    for bad in [
        "../Cargo.toml",
        "/../Cargo.toml",
        "css/../../src/lib.rs",
        "css/..",
        "..",
        "css\\tokens.css",
        "index.html\0",
        "index.html?x=1",
        "index.html#top",
        "//index.html",
        "ui/./app.js",
        "does-not-exist.js",
    ] {
        assert!(
            eva_web::asset(bad).is_none(),
            "expected asset({bad:?}) to be refused"
        );
    }
}

#[test]
fn every_referenced_asset_exists() {
    let html = std::str::from_utf8(eva_web::asset("index.html").unwrap().bytes)
        .expect("index.html is UTF-8");

    // Check every src="..." and href="..." attribute in index.html.
    for attr in ["src=\"", "href=\""] {
        let mut rest = html;
        while let Some(pos) = rest.find(attr) {
            let after = &rest[pos + attr.len()..];
            let end = after.find('"').expect("closing quote");
            let target = &after[..end];
            rest = &after[end + 1..];

            if target.is_empty() || target.starts_with('#') {
                continue;
            }
            assert!(
                eva_web::asset(target).is_some(),
                "index.html references missing asset: {target}"
            );
        }
    }

    // Check every ES module static import in ui/*.js.
    for path in eva_web::asset_paths() {
        if !path.starts_with("ui/") || !path.ends_with(".js") {
            continue;
        }
        let source = std::str::from_utf8(eva_web::asset(path).unwrap().bytes)
            .expect("JS file is UTF-8");
        for line in source.lines() {
            let trimmed = line.trim();
            if let Some(idx) = trimmed.find("from \"") {
                let after = &trimmed[idx + "from \"".len()..];
                if let Some(end) = after.find('"') {
                    let spec = &after[..end];
                    let resolved = if let Some(rel) = spec.strip_prefix("./") {
                        format!("ui/{rel}")
                    } else {
                        spec.to_string()
                    };
                    assert!(
                        eva_web::asset(&resolved).is_some(),
                        "{path} imports missing module: {spec} (resolved: {resolved})"
                    );
                }
            }
        }
    }
}

#[test]
fn no_embedded_web_file_contains_external_urls() {
    for path in eva_web::asset_paths() {
        let asset = eva_web::asset(path).unwrap();
        if asset.content_type.starts_with("image/png") {
            continue;
        }
        let text = std::str::from_utf8(asset.bytes).expect("embedded web asset is UTF-8");
        for (line_no, line) in text.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            let has_url = lower.contains("http://") || lower.contains("https://");
            if has_url {
                let is_license_comment = (lower.trim_start().starts_with("//")
                    || lower.trim_start().starts_with("/*")
                    || lower.trim_start().starts_with('*'))
                    && (lower.contains("license") || lower.contains("licence"));
                let is_svg_namespace = path.ends_with(".svg")
                    && lower.contains("xmlns=\"http://www.w3.org/2000/svg\"")
                    && !lower
                        .replace("xmlns=\"http://www.w3.org/2000/svg\"", "")
                        .contains("http://")
                    && !lower.contains("https://");
                assert!(
                    is_license_comment || is_svg_namespace,
                    "{path}:{} contains an external URL: {line}",
                    line_no + 1
                );
            }
        }
    }
}

#[test]
fn csp_forbids_external_origins_and_inline_scripts() {
    assert!(eva_web::CSP.contains("default-src 'none'"));
    assert!(eva_web::CSP.contains("script-src 'self'"));
    assert!(eva_web::CSP.contains("style-src 'self'"));
    assert!(eva_web::CSP.contains("connect-src 'self'"));
    assert!(!eva_web::CSP.contains("unsafe-inline"));
    assert!(!eva_web::CSP.contains("unsafe-eval"));
}

#[test]
fn markdown_formatter_never_uses_html_injection_apis() {
    for name in ["ui/markdown.js", "ui/math.js", "ui/table-chart.js"] {
        let js = std::str::from_utf8(eva_web::asset(name).unwrap().bytes).expect("the script is UTF-8");
        for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"] {
            assert!(!js.contains(forbidden), "{name} must not use {forbidden}");
        }
    }
}

#[test]
fn preview_sends_csp_and_serves_canned_routes() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // Index page + CSP header
    let (status, head, body) = http_get(addr, "/");
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(
        head.contains(&format!("Content-Security-Policy: {}", eva_web::CSP)),
        "missing strict CSP header:\n{head}"
    );
    assert!(head.contains("Content-Type: text/html; charset=utf-8"));
    assert!(body.contains("<title>Eva</title>"));

    // Health route
    let (status, _, body) = http_get(addr, "/api/health");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let health: Value = serde_json::from_str(&body).expect("valid health JSON");
    assert_eq!(health["status"], "ok");
    assert_eq!(health["bearer_auth_enforced"], false);

    // Overview route
    let (status, _, body) = http_get(addr, "/api/overview");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let overview: Value = serde_json::from_str(&body).expect("valid overview JSON");
    assert_eq!(overview["runs"]["available"], true);
    assert!(overview["runs"]["waiting"].as_u64().unwrap_or(0) >= 1);
    assert!(overview["runs"]["running"].as_u64().unwrap_or(0) >= 1);

    // Runs list route
    let (status, _, body) = http_get(addr, "/api/runs?scope=all&limit=100");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let list: Value = serde_json::from_str(&body).expect("valid runs list JSON");
    assert_eq!(list["available"], true);
    let runs = list["runs"].as_array().expect("runs array");
    assert!(runs.len() >= 4, "expected at least 4 canned runs");
    assert!(
        runs.iter()
            .any(|r| r["status"] == "blocked" && r["state_label"] == "Held back"),
        "expected a held-back run in canned fixtures"
    );
    assert!(
        runs.iter()
            .any(|r| r["state"] == "waiting" && r["state_label"] == "Waiting for you"),
        "expected a waiting run in canned fixtures"
    );

    // Held-back run detail
    let (status, _, body) = http_get(addr, "/api/runs/run-20261203-140000-b7c8");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let held: Value = serde_json::from_str(&body).expect("valid held-back detail JSON");
    assert_eq!(held["run"]["status"], "blocked");
    assert_eq!(held["run"]["state_label"], "Held back");
    let timeline = held["run"]["timeline"].as_array().expect("timeline array");
    assert!(
        timeline
            .iter()
            .any(|s| s["id"] == "guardrails" && s["state"] == "failed" && s["detail"].is_string()),
        "expected held-back reason on guardrails stage"
    );

    // Running run detail with live steps
    let (status, _, body) = http_get(addr, "/api/runs/run-20261203-160000-a1b2");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let running: Value = serde_json::from_str(&body).expect("valid running detail JSON");
    assert_eq!(running["run"]["state"], "running");
    assert!(
        !running["run"]["live"]["recent"]
            .as_array()
            .expect("live.recent array")
            .is_empty(),
        "expected live recent steps on running fixture"
    );

    // Unknown run returns 404
    let (status, _, _) = http_get(addr, "/api/runs/run-does-not-exist");
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    handle.stop();
}

#[test]
fn preview_serves_chat_approvals_and_local_routes() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // Threads & messages
    let (status, _, body) = http_get(addr, "/api/dots/eva/threads");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let threads: Value = serde_json::from_str(&body).expect("valid threads JSON");
    assert!(!threads["threads"].as_array().unwrap().is_empty());

    let (status, _, body) = http_get(addr, "/api/dots/eva/messages?thread_id=th-main");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let msgs: Value = serde_json::from_str(&body).expect("valid messages JSON");
    assert!(msgs["messages"].as_array().unwrap().is_empty());

    let (status, _, body) = http_get(addr, "/api/dots/eva/activity?thread_id=th-main");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let act: Value = serde_json::from_str(&body).expect("valid activity JSON");
    assert_eq!(act["running"], false);

    // Streaming chat turn
    let (status, head, body) = http_post(
        addr,
        "/api/dots/eva/chat/stream",
        r#"{"message":"What needs my attention?","thread_id":"th-main"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(head.contains("Content-Type: text/event-stream"));
    assert!(body.contains("event: activity"));
    assert!(body.contains("event: chunk"));
    assert!(body.contains("event: reply"));

    // Messages now contain the recorded turn
    let (status, _, body) = http_get(addr, "/api/dots/eva/messages?thread_id=th-main");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let msgs: Value = serde_json::from_str(&body).expect("valid messages JSON");
    assert_eq!(msgs["messages"].as_array().unwrap().len(), 2);

    // Approvals list + decide
    let (status, _, body) = http_get(addr, "/api/approvals?status=all");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let aprs: Value = serde_json::from_str(&body).expect("valid approvals JSON");
    assert_eq!(aprs["pending"], 1);
    let card_id = aprs["approvals"][0]["id"].as_str().expect("approval id");

    let (status, _, body) = http_post(
        addr,
        &format!("/api/approvals/{card_id}/decide"),
        r#"{"decision":"approve"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let decided: Value = serde_json::from_str(&body).expect("valid decide JSON");
    assert_eq!(decided["ok"], true);
    assert_eq!(decided["status"], "approved");
    assert_eq!(decided["card"]["status"], "approved");

    // All five /api/local/* routes
    let (status, _, body) = http_get(addr, "/api/local/hardware");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let hw: Value = serde_json::from_str(&body).expect("valid hardware JSON");
    assert!(hw["hardware"]["ram_gib"].as_f64().unwrap() > 0.0);
    let ts1 = hw["checked_at"].as_str().unwrap().to_string();

    let (status, _, body) = http_get(addr, "/api/local/doctor?fresh=1");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let doc: Value = serde_json::from_str(&body).expect("valid doctor JSON");
    assert!(!doc["rows"].as_array().unwrap().is_empty());
    assert_ne!(doc["checked_at"].as_str().unwrap(), ts1);

    let (status, _, body) = http_get(addr, "/api/local/servers");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let srv: Value = serde_json::from_str(&body).expect("valid servers JSON");
    assert!(!srv["endpoints"].as_array().unwrap().is_empty());

    let (status, _, body) = http_get(addr, "/api/local/recommendation");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let rec: Value = serde_json::from_str(&body).expect("valid recommendation JSON");
    assert!(rec["recommendation"]["reason"].is_string());
    assert!(rec["recommendation"]["pick"]["label"].is_string());

    let (status, _, body) = http_get(addr, "/api/local/models");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let models: Value = serde_json::from_str(&body).expect("valid models JSON");
    assert!(models["models"].as_array().unwrap().len() >= 2);

    handle.stop();
}

#[test]
fn markdown_formatter_safety_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        // No headless browser on this machine; static safety test still enforces no HTML injection APIs.
        return;
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test harness");
    let addr = listener.local_addr().expect("local addr");

    let harness_html: &'static [u8] = br#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Markdown safety</title></head>
<body>
  <div id="out"></div>
  <div id="result">PENDING</div>
  <script type="module" src="/harness.js"></script>
</body>
</html>"#;

    let harness_js: &'static [u8] = r##"import { renderMarkdown } from "/ui/markdown.js";

const payload = [
  "# Heading in C# ###",
  "",
  "Raw <script>window.__xss = true;</script> and <img src=x onerror=alert(1)> text.",
  "",
  "[bad js](javascript:alert(1)) and [bad data](data:text/html,<script>alert(1)</script>) and [safe link](https://example.com/docs) and [runs](#/runs).",
  "",
  "- Item one with `inline_code`",
  "- Item two with **bold** and *italic*",
  "",
  "| Column | Explanation |",
  "| --- | --- |",
  "| Alpha | A long enough prose explanation that should stack on narrow screens. |",
  "",
  "```js",
  "const x = '<script>nope</script>';",
  "```"
].join("\n");

const out = document.getElementById("out");
out.append(renderMarkdown(payload));

const checks = [];
if (out.querySelector(".md-heading")?.textContent !== "Heading in C#") checks.push("heading markers");
if (window.__xss) checks.push("script executed");
if (out.querySelector("script")) checks.push("script element present");
if (out.querySelector("img")) checks.push("img element present");
for (const el of out.querySelectorAll("*")) {
  for (const attr of el.attributes) {
    if (attr.name.toLowerCase().startsWith("on")) {
      checks.push("inline handler " + attr.name);
    }
  }
}
const links = Array.from(out.querySelectorAll("a"));
if (links.length !== 2) checks.push("expected 2 safe links, got " + links.length);
for (const a of links) {
  const href = a.getAttribute("href") || "";
  if (href.toLowerCase().startsWith("javascript:") || href.toLowerCase().startsWith("data:")) {
    checks.push("unsafe href " + href);
  }
}
const table = out.querySelector("table.md-table.is-prose-table");
if (!table) checks.push("missing prose table class");
const labeledCell = out.querySelector('td[data-label="Explanation"]');
if (!labeledCell) checks.push("missing data-label on table cell");
if (!out.querySelector("pre.md-pre code")) checks.push("missing fenced code block");

document.getElementById("result").textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
"##.as_bytes();

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = std::sync::Arc::clone(&stop);
    let server_thread = thread::spawn(move || {
        while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else { break };
            if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                continue;
            }
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            let target = req_line.split_whitespace().nth(1).unwrap_or("/");
            let (status, ct, body): (&str, &str, &[u8]) = match target {
                "/harness.html" => ("200 OK", "text/html; charset=utf-8", harness_html),
                "/harness.js" => ("200 OK", "application/javascript; charset=utf-8", harness_js),
                "/ui/markdown.js" | "/ui/math.js" | "/ui/table-chart.js" | "/ui/dom.js" => (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    eva_web::asset(target).unwrap().bytes,
                ),
                _ => ("404 Not Found", "text/plain; charset=utf-8", b"Not found"),
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                eva_web::CSP
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        }
    });
    wait_for_http_ready(addr, "/harness.html", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("markdown harness server ready");

    let url = format!("http://{addr}/harness.html");
    let mut session = launch_cdp_session(browser_bin);
    let result = session
        .open_and_wait(
            &url,
            1280,
            800,
            false,
            r#"(() => { const t = document.getElementById("result")?.textContent || ""; return t && t !== "PENDING" ? t : ""; })()"#,
            "markdown safety #result settled",
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .expect("markdown safety harness");
    drop(session);

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();

    assert_eq!(
        result.as_str(),
        Some("PASS"),
        "markdown safety test failed in headless Chromium: {result}"
    );
}

#[test]
fn preview_matches_daemon_shapes_and_supports_threads_and_route() {
    assert!(
        eva_web::asset("ui/view-settings.js").is_some(),
        "ui/view-settings.js must be embedded"
    );

    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // Overview includes dots, pending_approvals, version, route, and caps active/recent at 5
    let (status, _, body) = http_get(addr, "/api/overview");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let ov: Value = serde_json::from_str(&body).expect("valid overview JSON");
    assert!(ov["version"].is_string());
    assert!(ov["pending_approvals"].is_u64());
    let dots = ov["dots"].as_array().expect("overview dots array");
    assert!(dots.len() >= 2, "expected multiple dots in overview");
    assert!(dots.iter().any(|d| d["id"] == "eva" && d["role"].is_string()));
    let recent = ov["runs"]["recent"].as_array().expect("overview recent");
    assert!(recent.len() <= 5, "overview recent must be capped at 5");
    assert_eq!(recent.len(), 5, "fixture should exercise the 5-item cap");
    assert!(ov["runs"]["active"].as_array().unwrap().len() <= 5);
    assert_eq!(ov["runs"]["route"]["policy"], "default");
    assert!(recent[0].get("result").is_none(), "overview runs must omit detail fields");
    assert!(recent[0].get("timeline").is_none(), "overview runs must omit timeline");

    // /api/runs returns summaries without detail fields; /api/runs/{id} returns full detail
    let (status, _, body) = http_get(addr, "/api/runs?scope=all&limit=100");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let list: Value = serde_json::from_str(&body).expect("valid runs list JSON");
    let first_summary = &list["runs"].as_array().unwrap()[0];
    assert!(first_summary.get("task").is_none(), "/api/runs must omit task");
    assert!(first_summary.get("timeline").is_none(), "/api/runs must omit timeline");
    assert!(first_summary.get("result").is_none(), "/api/runs must omit result");
    if let Some(live) = first_summary.get("live").and_then(Value::as_object) {
        assert!(!live.contains_key("recent"), "/api/runs must omit live.recent");
    }

    let (status, _, body) = http_get(addr, "/api/runs/run-20261203-120550-6724");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let detail: Value = serde_json::from_str(&body).expect("valid run detail JSON");
    assert!(detail["run"]["task"]["text"].is_string());
    let links = detail["run"]["result"]["links"].as_array().expect("result links");
    assert!(!links.is_empty());
    assert!(links[0]["kind"].is_string(), "result links must have kind");
    assert!(links[0]["title"].is_string(), "result links must have title");
    assert!(links[0]["url"].is_string(), "result links must have url");

    // Per-dot threads & creating a thread
    let (status, _, body) = http_get(addr, "/api/dots/scout/threads");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let scout_threads: Value = serde_json::from_str(&body).expect("valid scout threads");
    assert!(
        scout_threads["threads"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["dot_id"] == "scout"),
        "threads must be filtered by dot_id"
    );

    let (status, _, body) = http_post(addr, "/api/dots/eva/threads", r#"{"title":"Release check"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let created: Value = serde_json::from_str(&body).expect("valid created thread");
    assert_eq!(created["thread"]["title"], "Release check");
    assert_eq!(created["thread"]["dot_id"], "eva");

    // GET / PUT /api/workbench/route
    let (status, _, body) = http_get(addr, "/api/workbench/route");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let route: Value = serde_json::from_str(&body).expect("valid route JSON");
    assert_eq!(route["policy"], "default");
    assert_eq!(route["policy_label"], "Eva chooses");

    let (status, _, body) = http_put(addr, "/api/workbench/route", r#"{"policy":"agy-only"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let updated: Value = serde_json::from_str(&body).expect("valid updated route JSON");
    assert_eq!(updated["policy"], "agy-only");
    assert_eq!(updated["policy_label"], "Antigravity only");
    assert_eq!(updated["source"], "owner");

    let (status, _, body) = http_put(addr, "/api/workbench/route", r#"{"policy":"everything"}"#);
    assert_eq!(status, "HTTP/1.1 422 Unprocessable Entity");
    let err: Value = serde_json::from_str(&body).expect("valid error JSON");
    assert_eq!(err["code"], "invalid_policy");

    handle.stop();
}

#[test]
fn short_title_worker_names_and_link_rule_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        return;
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test harness");
    let addr = listener.local_addr().expect("local addr");

    let harness_html: &'static [u8] = br#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Helpers test</title></head>
<body>
  <div id="out"></div>
  <div id="result">PENDING</div>
  <script type="module" src="/harness.js"></script>
</body>
</html>"#;

    let harness_js: &'static [u8] = r##"import { shortRunTitle, friendlyWorkerName } from "/ui/dom.js";
import { renderMarkdown } from "/ui/markdown.js";

const checks = [];

// 1. shortRunTitle
const multi = "First sentence is short. Second sentence should not appear here at all.";
if (shortRunTitle(multi) !== "First sentence is short.") {
  checks.push("multi-sentence failed: " + shortRunTitle(multi));
}
const longOne = "Add a dark-mode toggle to the settings page, persist the user preference across reloads, apply safe patch updates, and write the release receipt";
const cut = shortRunTitle(longOne, 80);
if (cut.length > 80 || !cut.endsWith("…")) {
  checks.push("long title cut failed: " + cut + " (len " + cut.length + ")");
}
if (cut.endsWith(" …")) {
  checks.push("long title ended with space before ellipsis");
}
if (shortRunTitle("") !== "Untitled run") {
  checks.push("empty title fallback failed");
}

// 2. friendlyWorkerName
const cases = [
  ["agy/agy-default", "Antigravity"],
  ["vertex/gemini-2.5-pro", "Vertex AI · gemini-2.5-pro"],
  ["codex-cli", "Codex"],
  ["claude-code", "Claude Code"],
  ["demo-model", "demo-model"],
];
for (const [input, expected] of cases) {
  const actual = friendlyWorkerName(input);
  if (actual !== expected) {
    checks.push("worker " + input + " => " + actual + " (expected " + expected + ")");
  }
}

// 3. Non-http(s) link rule in renderMarkdown
const md = [
  "See [settings.js](file:///home/user/demo-repo/web/ui/settings.js) and [readme](/home/user/demo-repo/README.md).",
  "Also [docs](https://example.com/docs) and [runs](#/runs) and [bad](javascript:alert(1)).",
].join("\n\n");
const out = document.getElementById("out");
out.append(renderMarkdown(md));

const links = Array.from(out.querySelectorAll("a"));
if (links.length !== 2) {
  checks.push("expected 2 links (https + #/runs), got " + links.length);
}
const codes = Array.from(out.querySelectorAll("code.md-code-inline"));
if (codes.length !== 2) {
  checks.push("expected 2 file code nodes, got " + codes.length);
} else {
  if (codes[0].textContent !== "settings.js" || codes[0].title !== "/home/user/demo-repo/web/ui/settings.js") {
    checks.push("file:// code node wrong: text=" + codes[0].textContent + " title=" + codes[0].title);
  }
  if (codes[1].textContent !== "README.md" || codes[1].title !== "/home/user/demo-repo/README.md") {
    checks.push("path code node wrong: text=" + codes[1].textContent + " title=" + codes[1].title);
  }
}

document.getElementById("result").textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
"##.as_bytes();

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = std::sync::Arc::clone(&stop);
    let server_thread = thread::spawn(move || {
        while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else { break };
            if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                continue;
            }
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            let target = req_line.split_whitespace().nth(1).unwrap_or("/");
            let (status, ct, body): (&str, &str, &[u8]) = match target {
                "/harness.html" => ("200 OK", "text/html; charset=utf-8", harness_html),
                "/harness.js" => ("200 OK", "application/javascript; charset=utf-8", harness_js),
                "/ui/markdown.js" | "/ui/math.js" | "/ui/table-chart.js" | "/ui/dom.js" => (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    eva_web::asset(target).unwrap().bytes,
                ),
                _ => ("404 Not Found", "text/plain; charset=utf-8", b"Not found"),
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                eva_web::CSP
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        }
    });
    wait_for_http_ready(addr, "/harness.html", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("helpers harness server ready");

    let url = format!("http://{addr}/harness.html");
    let mut session = launch_cdp_session(browser_bin);
    let result = session
        .open_and_wait(
            &url,
            1280,
            800,
            false,
            r#"(() => { const t = document.getElementById("result")?.textContent || ""; return t && t !== "PENDING" ? t : ""; })()"#,
            "short title and worker name helpers #result settled",
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .expect("helpers harness");
    drop(session);

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();

    assert_eq!(
        result.as_str(),
        Some("PASS"),
        "helpers test failed in headless Chromium: {result}"
    );
}

#[test]
fn new_views_embedded_and_safe() {
    for path in ["ui/view-machines.js", "ui/add-computer.js", "ui/connect-computers.js", "ui/other-evas.js", "ui/free-work.js", "ui/session-list.js",
        "ui/other-session.js", "ui/hub.js", "ui/computer-names.js", "ui/view-plugins.js", "ui/view-routines.js"] {
        let asset = eva_web::asset(path).unwrap_or_else(|| panic!("{path} must be embedded"));
        let js = std::str::from_utf8(asset.bytes).expect("JS file is UTF-8");
        for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"] {
            assert!(
                !js.contains(forbidden),
                "{path} must not use {forbidden}"
            );
        }
    }
}

#[test]
fn the_styles_for_other_computers_are_embedded_and_linked() {
    let index = std::str::from_utf8(eva_web::asset("index.html").expect("index.html").bytes).unwrap();
    for path in ["css/computers.css", "css/free-work.css", "css/all-sessions.css", "css/other-session.css", "css/hub.css"] {
        assert!(eva_web::asset(path).is_some(), "{path} must be embedded");
        assert!(index.contains(&format!("href=\"/{path}\"")), "index.html must link {path}");
    }
}

#[test]
fn projects_view_is_embedded_safe_and_in_plain_words() {
    let asset = eva_web::asset("ui/view-projects.js").expect("ui/view-projects.js must be embedded");
    let js = std::str::from_utf8(asset.bytes).expect("JS file is UTF-8");
    for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"] {
        assert!(!js.contains(forbidden), "view-projects.js must not use {forbidden}");
    }
    // Words people see: "project", "folder", "switch off"; never internal names.
    let lower = js.to_lowercase();
    for word in ["workspace root", "cwd", "harness", "tier", "lane"] {
        assert!(!lower.contains(word), "view-projects.js must not say {word:?}");
    }
    for phrase in ["Add a project", "No project", "Switched off (", "The folder is not touched"] {
        assert!(js.contains(phrase), "view-projects.js should say {phrase:?}");
    }
    // Folds are buttons that say whether they are open.
    assert!(js.contains("\"aria-expanded\""));
    assert!(js.contains("\"aria-controls\""));
    assert!(eva_web::asset("css/projects.css").is_some(), "css/projects.css must be embedded");
    let index = std::str::from_utf8(eva_web::asset("index.html").expect("index.html").bytes).unwrap();
    assert!(index.contains("/css/projects.css"), "index.html must link the projects stylesheet");
}

#[test]
fn add_project_uses_the_server_home_for_pasted_paths_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping Add project check: no headless browser installed");
        return;
    };
    let driver = r##"
    await waitForState(() => document.getElementById("chat-input"), "Chat loaded");
    const { openAddProjectDialog } = await import("/ui/view-projects.js");
    const original = window.fetch;
    let home, submitted;
    window.fetch = async (input, init = {}) => {
      const path = new URL(input.url || input, location.href).pathname;
      if (path === "/api/local/folders") {
        return Response.json({ path: home, parent: null, folders: [], truncated: false });
      }
      if (path === "/api/local/projects" && init.method === "POST") {
        submitted = JSON.parse(init.body).folder;
        return Response.json({ project: { name: "demo", folder: submitted } });
      }
      return original.call(window, input, init);
    };
    try {
      const drive = "D:\\Users\\demo";
      const folder = drive + "\\dev\\My project";
      for (const [root, pasted, expected] of [
        [drive, ' "' + folder + '" ', folder],
        [drive, folder, folder],
        ["/home/user", '"draft notes"', '"draft notes"'],
      ]) {
        home = root;
        submitted = null;
        openAddProjectDialog({});
        const dlg = document.getElementById("project-dialog");
        await waitForState(() => dlg.querySelector('.proj-folder-list[aria-busy="false"]'), "Server home loaded");
        const input = dlg.querySelector("#proj-paste");
        const sample = home + (home === drive ? "\\dev\\web-app" : "/dev/web-app");
        if (input.placeholder !== sample || !dlg.textContent.includes(home)) issues.push("Wrong folder hint for " + home);
        if (dlg.textContent.includes("Copy as path") !== (home === drive)) issues.push("Wrong Explorer tip for " + home);
        const body = dlg.querySelector(".dialog-body");
        if (body.scrollWidth > body.clientWidth + 1) issues.push("Add project overflows at " + window.innerWidth);
        input.value = pasted;
        input.dispatchEvent(new Event("input", { bubbles: true }));
        input.form.requestSubmit();
        await waitForState(() => !dlg.open, "Project added");
        if (submitted !== expected) issues.push("Expected " + expected + ", got " + submitted);
      }
    } finally {
      window.fetch = original;
    }
"##;
    run_headless_driver(
        browser_bin,
        "#/chat",
        "/add-project-path-driver.js",
        driver,
        "add-project-path-result",
        &[("1280,800", false), ("390,844", true)],
        6000,
    );
}

#[test]
fn add_project_rechecks_host_folders_and_recovers_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping project picker check: no headless browser installed");
        return;
    };
    let driver = r##"
    await waitForState(() => document.getElementById("chat-input"), "Chat loaded");
    const { openAddProjectDialog } = await import("/ui/view-projects.js");
    const $ = selector => document.querySelector("#project-dialog " + selector);
    const check = (ok, why) => { if (!ok) issues.push(why); };
    const home = "D:\\Users\\demo";
    const docs = home + "\\Documents";
    const name = "long-name".repeat(15);
    const folder = docs + "\\" + name;
    const posted = [], reads = [];
    let release, restored = false;
    const original = window.fetch;
    window.fetch = async (input, init = {}) => {
      const url = new URL(input.url || input, location.href);
      if (url.pathname === "/api/local/folders") {
        const path = url.searchParams.get("path") || "";
        reads.push(path);
        if (reads.length === 1) return new Promise(resolve => { release = resolve; });
        if (reads.length === 2) {
          return Response.json({ code: "forbidden", error: "Owner access required." }, { status: 403 });
        }
        if (path === home + "\\Desktop") {
          return Response.json({ code: "folder_missing", error: "Folder moved." }, { status: 400 });
        }
        const names = path === folder ? [] : path === docs ? [name] :
          restored ? ["Desktop", "Documents"] : ["AppData", "Desktop"];
        return Response.json({ path: path || home, parent: path === folder ? docs : path === docs ? home : null,
          windows_project_add: restored,
          folders: names.map(name => ({ name, path: (path || home) + "\\" + name })), truncated: false });
      }
      if (url.pathname === "/api/local/projects" && init.method === "POST") {
        const value = JSON.parse(init.body).folder;
        posted.push(value);
        return value === folder ? Response.json({ project: { name, folder } }) :
          Response.json({ code: "outside_home", error: "Run eva project add elsewhere." }, { status: 400 });
      }
      return original.call(window, input, init);
    };
    try {
      openAddProjectDialog({});
      const dlg = document.getElementById("project-dialog");
      dlg.close();
      openAddProjectDialog({ suggestions: [{ name: "AppData", folder: home + "\\AppData" }] });
      await waitForState(() => $("[role=alert]"), "host access error");
      check(!$("#proj-paste") && !$(".proj-suggest"), "offered a project without a host listing");
      $("#proj-refresh").click();
      await waitForState(() => $(".proj-documents-hint"), "Documents recovery");
      release(Response.json({ path: "/home/demo/previous", parent: null, folders: [] }));
      await new Promise(resolve => requestAnimationFrame(resolve));
      check(dlg.textContent.includes(home) && !dlg.textContent.includes("AppData") &&
        !dlg.textContent.includes("previous") && dlg.textContent.includes("OneDrive"), "stale home or private suggestion");
      check(reads.length === 3 && reads.every(path => !path), "probed an unlisted folder");
      check(!$("#proj-add-here"), "offered to add the entire home folder");
      const paste = $("#proj-paste");
      paste.value = '"C:\\Other\\Example"';
      paste.dispatchEvent(new Event("input", { bubbles: true }));
      paste.form.requestSubmit();
      await waitForState(() => $("[role=alert]"), "outside home");
      check(!dlg.textContent.includes("eva project add") && $("#proj-paste").value === paste.value,
        "lost pasted path or suggested an unsupported Windows route");
      restored = true;
      $("#proj-folder-0").click();
      await waitForState(() => $("#proj-folder-1") && $("[role=alert]")?.textContent.includes("moved"), "recovered home");
      check(!$(".proj-documents-hint") && $("#proj-paste").value === paste.value, "stale hint or draft loss");
      check($(".proj-other-drive")?.textContent.includes("Add project folder…")
        && $(".proj-other-drive")?.textContent.includes("eva project add"), "missing desktop folder options");
      const key = value => document.activeElement.dispatchEvent(new KeyboardEvent("keydown", {
        key: value, bubbles: true, cancelable: true,
      }));
      key("ArrowDown");
      key("Enter");
      await waitForState(() => $("#proj-crumb-1"), "opened Documents");
      check(document.activeElement.dataset.path === folder, "keyboard did not reach the first folder");
      key("Enter");
      await waitForState(() => $("#proj-crumb-2"), "opened project");
      for (const selector of [".dialog-body", ".proj-crumbs", ".proj-add-row"]) {
        const node = $(selector);
        check(node.scrollWidth <= node.clientWidth + 1, selector + " overflow at " + innerWidth);
      }
      check(posted.length === 1 && posted[0] === "C:\\Other\\Example", "navigation added a project");
      $("#proj-add-here").click();
      await waitForState(() => !dlg.open, "project added");
      check(posted.length === 2 && posted[1] === folder, "added the wrong folder");
    } finally {
      window.fetch = original;
    }
"##;
    run_headless_driver(
        browser_bin,
        "#/chat",
        "/add-project-host-driver.js",
        driver,
        "add-project-host-result",
        &[("1280,800", false), ("375,740", true), ("320,640", false)],
        6000,
    );
}

#[test]
fn preview_serves_machines_plugins_kits_and_sessions() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // GET /api/local/machines
    let (status, _, body) = http_get(addr, "/api/local/machines");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let machines: Value = serde_json::from_str(&body).expect("valid machines JSON");
    assert_eq!(machines["add_command"], "eva machines add <name> <user@host>");
    let list = machines["machines"].as_array().expect("machines array");
    assert!(list.len() >= 2);
    assert!(list.iter().any(|m| m["name"] == "gpu-box" && m["last_check"]["pq_kex"] == true));
    assert!(list.iter().any(|m| m["name"] == "build-node" && m["last_check"].is_null()));

    // POST /api/local/machines/{name}/check (valid)
    let (status, _, body) = http_post(addr, "/api/local/machines/build-node/check", "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let checked: Value = serde_json::from_str(&body).expect("valid machine check JSON");
    assert_eq!(checked["machine"]["name"], "build-node");
    assert_eq!(checked["machine"]["last_check"]["reachable"], true);
    assert_eq!(checked["machine"]["last_check"]["pq_kex"], false);
    assert!(checked["machine"]["last_check"]["kex_algorithm"].is_string());

    // POST /api/local/machines/{name}/check (unknown)
    let (status, _, body) = http_post(addr, "/api/local/machines/no-such-box/check", "{}");
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    let err: Value = serde_json::from_str(&body).expect("valid 404 JSON");
    assert_eq!(err["code"], "not_found");

    // GET /api/local/plugins
    let (status, _, body) = http_get(addr, "/api/local/plugins");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let plugins: Value = serde_json::from_str(&body).expect("valid plugins JSON");
    let plist = plugins["plugins"].as_array().expect("plugins array");
    assert!(plist.iter().any(|p| p["added"] == true && p["needs_key"] == false));
    assert!(plist.iter().any(|p| p["added"] == true && p["needs_key"] == true));
    assert!(plist.iter().any(|p| p["added"] == false));

    // GET /api/local/kits
    let (status, _, body) = http_get(addr, "/api/local/kits");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let kits: Value = serde_json::from_str(&body).expect("valid kits JSON");
    let klist = kits["kits"].as_array().expect("kits array");
    assert!(!klist.is_empty());
    assert!(!klist[0]["skills"].as_array().unwrap().is_empty());

    // GET /api/local/sessions (valid folder)
    let (status, _, body) = http_get(addr, "/api/local/sessions?folder=%2Fhome%2Fuser%2Fdemo-repo&limit=2");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let sess: Value = serde_json::from_str(&body).expect("valid sessions JSON");
    assert_eq!(sess["folder"], "/home/user/demo-repo");
    assert_eq!(sess["sessions"].as_array().unwrap().len(), 2);

    // GET /api/local/sessions (missing folder -> 400)
    let (status, _, body) = http_get(addr, "/api/local/sessions?folder=%2Fdoes-not-exist");
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let err: Value = serde_json::from_str(&body).expect("valid 400 JSON");
    assert_eq!(err["code"], "bad_request");
    assert_eq!(err["error"], "Choose an existing folder.");

    // Default unnamed thread messages exist for eva
    let (status, _, body) = http_get(addr, "/api/dots/eva/messages");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let default_msgs: Value = serde_json::from_str(&body).expect("valid default messages JSON");
    assert!(!default_msgs["messages"].as_array().unwrap().is_empty());

    handle.stop();
}

#[test]
fn preview_serves_lanes_carry_notices_and_doctor_command_fix() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // GET /api/local/lanes
    let (status, _, body) = http_get(addr, "/api/local/lanes");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let lanes_doc: Value = serde_json::from_str(&body).expect("valid lanes JSON");
    let lanes = lanes_doc["lanes"].as_array().expect("lanes array");
    assert!(lanes.len() >= 3);
    assert!(lanes.iter().any(|l| l["reachable"] == true && l["read_only"] == false));
    assert!(lanes.iter().any(|l| l["reachable"] == false));
    assert!(lanes.iter().any(|l| l["read_only"] == true));

    // POST /api/local/sessions/carry (valid)
    let (status, _, body) = http_post(
        addr,
        "/api/local/sessions/carry",
        r#"{"folder":"/home/user/demo-repo","id":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let carried: Value = serde_json::from_str(&body).expect("valid carry JSON");
    assert!(carried["id"].is_string());
    assert_eq!(carried["source_tool"], "claude-code");
    assert!(carried["source_title"].is_string());
    assert!(carried["message_count"].as_u64().unwrap_or(0) > 0);
    assert!(carried["continue_command"]
        .as_str()
        .unwrap_or("")
        .starts_with("eva history resume "));

    // POST /api/local/sessions/carry (unknown session -> 404)
    let (status, _, _) = http_post(
        addr,
        "/api/local/sessions/carry",
        r#"{"folder":"/home/user/demo-repo","id":"unknown-session"}"#,
    );
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    // POST /api/local/sessions/carry (missing folder -> 400)
    let (status, _, _) = http_post(
        addr,
        "/api/local/sessions/carry",
        r#"{"folder":"/does-not-exist","id":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");

    // Chat notices: separate vs omitted
    let (status, _, body) = http_post(
        addr,
        "/api/dots/eva/chat",
        r#"{"message":"Status check","thread_id":"th-main","notices":"separate"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let with_notices: Value = serde_json::from_str(&body).expect("valid chat JSON");
    assert!(
        !with_notices["reply"]["notices"]
            .as_array()
            .expect("notices array when separate requested")
            .is_empty()
    );

    let (status, _, body) = http_post(
        addr,
        "/api/dots/eva/chat",
        r#"{"message":"Plain check","thread_id":"th-main"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let without_notices: Value = serde_json::from_str(&body).expect("valid chat JSON");
    assert!(without_notices["reply"].get("notices").is_none());

    // Stored messages fixture has notices on th-morning, none on default thread
    let (status, _, body) = http_get(addr, "/api/dots/eva/messages?thread_id=th-morning");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let morning: Value = serde_json::from_str(&body).expect("valid morning messages JSON");
    assert!(morning["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["notices"].is_array()));

    // Doctor fixture includes a command fix
    let (status, _, body) = http_get(addr, "/api/local/doctor");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let doc: Value = serde_json::from_str(&body).expect("valid doctor JSON");
    assert!(doc["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["fix"].as_str().unwrap_or("").contains("chmod 700")));

    handle.stop();
}

#[test]
fn polish_pass_views_and_fallbacks_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        return;
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test harness");
    let addr = listener.local_addr().expect("local addr");

    let harness_html: &'static [u8] = br#"<!doctype html>
<html>
<head><meta charset="utf-8"><title>Polish pass tests</title></head>
<body>
  <svg class="sprite" aria-hidden="true" focusable="false">
    <symbol id="i-notice-backup" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /></symbol>
    <symbol id="i-notice-draft" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /></symbol>
    <symbol id="i-notice-memory" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /></symbol>
    <symbol id="i-notice-page" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /></symbol>
    <symbol id="i-notice-task" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /></symbol>
    <symbol id="i-notice-info" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /></symbol>
  </svg>
  <template id="icon-tpl"><svg class="icon" aria-hidden="true"><use href=""></use></svg></template>
  <div id="live-announcer"></div>
  <div id="mount"></div>
  <div id="result">PENDING</div>
  <script type="module" src="/harness.js"></script>
</body>
</html>"#;

    let harness_js: &'static [u8] = r##"import { parseDoctorFix, renderComputer } from "/ui/view-computer.js";
import { renderChat, renderBringChatPanel } from "/ui/view-chat.js";
import { renderPlugins } from "/ui/view-plugins.js";
import { renderSettings } from "/ui/view-settings.js";

const checks = [];
const mount = document.getElementById("mount");

// 1. parseDoctorFix & This computer command box rendering
const f1 = parseDoctorFix("Run: chmod 700 /home/user/.eva");
if (f1.command !== "chmod 700 /home/user/.eva" || f1.sentence.includes("chmod")) {
  checks.push("f1 failed: " + JSON.stringify(f1));
}
const f2 = parseDoctorFix('Add your user to the docker group; run "sudo usermod -aG docker $USER", then log out and back in.');
if (f2.command !== "sudo usermod -aG docker $USER" || f2.sentence.includes("usermod")) {
  checks.push("f2 failed: " + JSON.stringify(f2));
}
const f3 = parseDoctorFix("Start the Docker daemon (on Linux: sudo systemctl start docker).");
if (f3.command !== "sudo systemctl start docker" || f3.sentence.includes("systemctl")) {
  checks.push("f3 failed: " + JSON.stringify(f3));
}
const f4 = parseDoctorFix("Unlock your desktop keyring.");
if (f4.command !== "" || f4.sentence !== "Unlock your desktop keyring.") {
  checks.push("f4 failed: " + JSON.stringify(f4));
}

renderComputer(mount, {
  loading: false,
  refreshing: false,
  error: "",
  hardware: null,
  doctor: {
    rows: [
      { id: "perms", title: "Permissions", status: "warn", detail: "Too open", fix: "Run: chmod 700 /home/user/.eva" },
      { id: "vault", title: "Vault", status: "warn", detail: "Locked", fix: "Unlock your desktop keyring." },
    ],
  },
  servers: null,
  onCheckAgain: () => {},
});
const cmdBoxes = mount.querySelectorAll(".doctor-fix .cmd-box .cmd-code");
if (cmdBoxes.length !== 1 || cmdBoxes[0].textContent !== "chmod 700 /home/user/.eva") {
  checks.push("doctor command box count/text wrong: " + cmdBoxes.length);
}
for (const textNode of mount.querySelectorAll(".doctor-fix-text")) {
  if (textNode.textContent.includes("chmod 700")) {
    checks.push("doctor command leaked inline into sentence");
  }
}

// 2. Chat notices vs reply without notices
renderChat(mount, {
  loading: false,
  error: "",
  dots: [{ id: "eva", name: "Eva", enabled: true }],
  activeDotId: "eva",
  threads: [],
  hasDefaultMessages: false,
  activeThreadId: "",
  newDraft: false,
  creatingThread: false,
  messages: [
    {
      id: 1,
      sender: "assistant",
      content: "Answer with notes.",
      notices: [
        { kind: "backup_model", text: "Used backup model." },
        { kind: "memory_saved", text: "Saved memory." },
      ],
    },
    { id: 2, sender: "assistant", content: "Plain answer." },
  ],
  approvals: [],
  runsData: null,
  streaming: null,
  draft: "",
  decidingApprovalId: "",
  confirmingApproval: null,
  approvalErrors: {},
  onSelectDot: () => {},
  onSelectThread: () => {},
  onNewThread: () => {},
  onOpenBringChat: () => {},
  onDraftChange: () => {},
  onSend: () => {},
  onStop: () => {},
  onRequestConfirmApproval: () => {},
  onCancelConfirmApproval: () => {},
  onConfirmDecideApproval: () => {},
  onRetry: () => {},
});
const msgArticles = mount.querySelectorAll("article.chat-msg");
if (msgArticles.length !== 2) {
  checks.push("expected 2 chat messages, got " + msgArticles.length);
} else {
  const firstNotices = msgArticles[0].querySelectorAll(".chat-msg-notice");
  if (firstNotices.length !== 2) checks.push("expected 2 notices on first message");
  if (msgArticles[0].querySelector(".chat-bubble").textContent.includes("Used backup model")) {
    checks.push("notice text leaked into answer bubble");
  }
  const useHref = firstNotices[0].querySelector("use").getAttribute("href");
  if (useHref !== "#i-notice-backup") checks.push("unexpected notice icon: " + useHref);
  if (msgArticles[1].querySelector(".chat-msg-notices")) {
    checks.push("plain message without notices should not render notice list");
  }
}

// 3. Plugins & Starter kits disclosure rows
renderPlugins(mount, {
  loading: false,
  error: "",
  pluginsData: {
    plugins: [
      { id: "gmail", label: "Gmail", category: "Communication", summary: "Draft replies.", added: false, needs_key: false },
    ],
  },
  kitsData: {
    kits: [
      { id: "web", name: "Web", summary: "Frontend tools.", skills: [{ name: "layout-review", description: "Check layout." }] },
    ],
  },
  activeTab: "plugins",
  searchQuery: "",
  expandedPluginIds: new Set(),
  expandedKitIds: new Set(),
  onTogglePlugin: () => {},
  onToggleKit: () => {},
  onTabChange: () => {},
  onSearchChange: () => {},
  onRetry: () => {},
});
const pluginDetail = mount.querySelector("details.disclosure-row");
if (!pluginDetail || pluginDetail.open) {
  checks.push("plugin row should be closed disclosure by default");
}
if (!pluginDetail || !pluginDetail.querySelector(".cmd-code").textContent.includes("eva plugins add gmail")) {
  checks.push("plugin disclosure missing command box");
}

renderPlugins(mount, {
  loading: false,
  error: "",
  pluginsData: { plugins: [] },
  kitsData: {
    kits: [
      { id: "web", name: "Web", summary: "Frontend tools.", skills: [{ name: "layout-review", description: "Check layout." }] },
    ],
  },
  activeTab: "kits",
  searchQuery: "",
  expandedPluginIds: new Set(),
  expandedKitIds: new Set(),
  onTogglePlugin: () => {},
  onToggleKit: () => {},
  onTabChange: () => {},
  onSearchChange: () => {},
  onRetry: () => {},
});
const kitDetail = mount.querySelector("details.disclosure-row");
if (!kitDetail || kitDetail.open) {
  checks.push("kit row should be closed disclosure by default");
}
if (!kitDetail || !kitDetail.querySelector(".cmd-code").textContent.includes("eva kits plan web")) {
  checks.push("kit disclosure missing command box");
}

// 4. Settings lanes + 404 fallback
renderSettings(mount, {
  lanesUnavailable: false,
  lanesData: {
    lanes: [
      { id: "l1", label: "Local GPU", kind: "local", enabled: true, read_only: false, reachable: true },
      { id: "l2", label: "Backup cloud", kind: "cloud", enabled: true, read_only: true, reachable: false },
    ],
  },
  onThemeChange: () => {},
  onSignOut: () => {},
  onChangePolicy: () => {},
  onRetryRoute: () => {},
});
const settingsText = mount.textContent;
for (const expected of ["Models in the settings file", "Local model on this computer", "Cloud model", "Reachable", "Not reachable", "Backup, read-only", "moves down the list"]) {
  if (!settingsText.includes(expected)) checks.push("settings lanes missing: " + expected);
}
// The list of shortcuts names the section too, so look for the section itself.
if (!mount.querySelector("#settings-models-order-panel")) checks.push("settings lanes have no section");

renderSettings(mount, {
  lanesUnavailable: true,
  lanesData: null,
  onThemeChange: () => {},
  onSignOut: () => {},
  onChangePolicy: () => {},
  onRetryRoute: () => {},
});
if (mount.querySelector("#settings-models-order-panel")) {
  checks.push("settings lanes should be omitted when unavailable (404)");
}

// 5. Bring a chat along + 404 fallback
const sampleReport = {
  folder: "/home/user/demo-repo",
  sessions: [{ id: "s1", tool: "claude-code", title: "Fix build", when: "2026-12-03T15:40:00Z", turns: 4 }],
};
renderBringChatPanel(mount, {
  folder: "/home/user/demo-repo",
  loading: false,
  error: "",
  report: sampleReport,
  carryingId: "",
  carriedById: {},
  carryErrors: {},
  carryUnsupported: false,
  onFolderChange: () => {},
  onSubmit: () => {},
  onCarry: () => {},
});
if (!mount.textContent.includes("Bring along")) checks.push("missing Bring along button");
if (mount.textContent.includes("coming soon")) checks.push("legacy note should be hidden when carry is supported");

renderBringChatPanel(mount, {
  folder: "/home/user/demo-repo",
  loading: false,
  error: "",
  report: sampleReport,
  carryingId: "",
  carriedById: {
    s1: { id: "carry-s1", source_tool: "claude-code", source_title: "Fix build", message_count: 8, continue_command: "eva history resume carry-s1" },
  },
  carryErrors: {},
  carryUnsupported: false,
  onFolderChange: () => {},
  onSubmit: () => {},
  onCarry: () => {},
});
if (!mount.textContent.includes("Brought along") || !mount.textContent.includes("eva history resume carry-s1")) {
  checks.push("carried state missing done/command");
}

renderBringChatPanel(mount, {
  folder: "/home/user/demo-repo",
  loading: false,
  error: "",
  report: sampleReport,
  carryingId: "",
  carriedById: {},
  carryErrors: {},
  carryUnsupported: true,
  onFolderChange: () => {},
  onSubmit: () => {},
  onCarry: () => {},
});
if (mount.textContent.includes("Bring along")) checks.push("Bring along button should hide on 404 fallback");
if (!mount.textContent.includes("coming soon")) checks.push("legacy sentence should show on 404 fallback");
const fallbackCmd = mount.querySelector(".bring-chat-note .cmd-code")?.textContent?.trim() || "";
if (fallbackCmd !== "eva history --all") checks.push("fallback command should run as-is: " + fallbackCmd);

document.getElementById("result").textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
"##.as_bytes();

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = std::sync::Arc::clone(&stop);
    let server_thread = thread::spawn(move || {
        while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else { break };
            if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            // The browser may open a spare connection and say nothing on it. The others must not wait for it.
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                continue;
            }
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            let target = req_line.split_whitespace().nth(1).unwrap_or("/");
            let (status, ct, body): (&str, &str, &[u8]) = match target {
                "/harness.html" => ("200 OK", "text/html; charset=utf-8", harness_html),
                "/harness.js" => ("200 OK", "application/javascript; charset=utf-8", harness_js),
                other => match eva_web::asset(other) {
                    Some(a) => ("200 OK", a.content_type, a.bytes),
                    None => ("404 Not Found", "text/plain; charset=utf-8", b"Not found"),
                },
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                eva_web::CSP
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        }
    });
    wait_for_http_ready(addr, "/harness.html", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("polish pass harness server ready");

    let url = format!("http://{addr}/harness.html");
    let mut session = launch_cdp_session(browser_bin);
    let result = session
        .open_and_wait(
            &url,
            1280,
            800,
            false,
            r#"(() => { const t = document.getElementById("result")?.textContent || ""; return t && t !== "PENDING" ? t : ""; })()"#,
            "polish pass #result settled",
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .expect("polish pass harness");
    drop(session);

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();

    assert_eq!(
        result.as_str(),
        Some("PASS"),
        "polish pass headless test failed: {result}"
    );
}

#[test]
fn version_banner_and_404_fallbacks_against_mock_daemon_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        return;
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock daemon");
    let addr = listener.local_addr().expect("local addr");

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_flag = std::sync::Arc::clone(&stop);

    let server_thread = thread::spawn(move || {
        let mut health_calls: usize = 0;
        for stream in listener.incoming() {
            if stop_flag.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                continue;
            }
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            let target = req_line.split_whitespace().nth(1).unwrap_or("/");
            let path = target.split('?').next().unwrap_or(target);

            let (status, ct, body): (&str, &str, Vec<u8>) = match path {
                "/api/health" => {
                    health_calls += 1;
                    let ver = if health_calls == 1 { "0.1.0" } else { "0.2.0" };
                    let json = format!(
                        r#"{{"service":"eva-d","version":"{ver}","bearer_auth_enforced":false,"status":"ok"}}"#
                    );
                    ("200 OK", "application/json; charset=utf-8", json.into_bytes())
                }
                "/api/workbench/route" => (
                    "200 OK",
                    "application/json; charset=utf-8",
                    br#"{"policy":"default","policy_label":"Eva chooses","agy":{"installed":true}}"#.to_vec(),
                ),
                "/api/approvals" => (
                    "200 OK",
                    "application/json; charset=utf-8",
                    br#"{"approvals":[],"pending":0}"#.to_vec(),
                ),
                "/api/local/lanes" => (
                    "404 Not Found",
                    "application/json; charset=utf-8",
                    br#"{"error":"Not found"}"#.to_vec(),
                ),
                "/favicon.ico" => ("204 No Content", "image/x-icon", Vec::new()),
                other => match eva_web::asset(other) {
                    Some(a) => ("200 OK", a.content_type, a.bytes.to_vec()),
                    None => ("404 Not Found", "text/plain; charset=utf-8", b"Not found".to_vec()),
                },
            };

            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
                body.len(),
                eva_web::CSP
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });

    // Probe `/` (not `/api/health`) so health_calls stays 0 until the page loads.
    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("mock daemon ready");

    // Open Settings directly and wait for the 10s health poll to flip version 0.1.0 -> 0.2.0.
    let url = format!("http://{addr}/#/settings");
    let mut session = launch_cdp_session(browser_bin);
    let state = session
        .open_and_wait(
            &url,
            1280,
            800,
            false,
            r##"(() => {
                const banner = document.getElementById("version-banner");
                const h1 = document.querySelector("#main-content h1");
                if (!banner || banner.hidden || !h1 || h1.textContent.trim() !== "Settings") return null;
                return {
                    bannerText: banner.textContent || "",
                    lanes: !!document.getElementById("settings-models-order-panel"),
                };
            })()"##,
            "version banner visible on Settings",
            Duration::from_secs(60),
        )
        .expect("version banner and 404 fallbacks");
    drop(session);

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();

    let banner_text = state["bannerText"].as_str().unwrap_or("");
    assert!(
        banner_text.contains("A newer version of Eva is running."),
        "missing version banner text: {banner_text}"
    );
    assert!(
        state["lanes"] == false,
        "Settings should omit lanes section when /api/local/lanes returns 404"
    );
}

#[test]
fn phone_chat_sheet_and_composer_layout_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        return;
    };

    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();
    let mut session = launch_cdp_session(browser_bin);

    // Check desktop (1280x800) and phone (390x844) across routes, verifying zero page errors.
    for (viewport, route, expr, state_name) in [
        (
            "1280,800",
            "#/",
            r##"Boolean(document.getElementById("chat-input") && document.body.dataset.rail === "in" && document.querySelector("#one-list .chat-thread-item"))"##,
            "Chat composer and rail list",
        ),
        (
            "1280,800",
            "#/computer",
            r#"(document.getElementById("main-content")?.textContent || "").includes("chmod 700 /home/user/.eva")"#,
            "This computer doctor command box",
        ),
        (
            "1280,800",
            "#/plugins",
            r#"Boolean(document.querySelector(".disclosure-row"))"#,
            "Plugins disclosure rows",
        ),
        (
            "1280,800",
            "#/settings",
            r#"(() => { const btn = document.getElementById("settings-cat-models"); if (btn) btn.click(); return (document.getElementById("main-content")?.textContent || "").includes("Models in the settings file"); })()"#,
            "Settings lanes panel",
        ),
        (
            "375,667",
            "#/",
            r#"(() => { const h = document.getElementById("header"); const btn = document.getElementById("chat-threads-btn"); const c = document.getElementById("chat-input"); return Boolean(c && h && btn && !btn.hidden && h.scrollWidth <= h.clientWidth && document.documentElement.scrollWidth <= window.innerWidth && c.getBoundingClientRect().bottom <= window.innerHeight + 1); })()"#,
            "Small phone chat header fits without overflow and composer stays in viewport",
        ),
        (
            "390,844",
            "#/",
            r##"(() => { const c = document.getElementById("chat-input"); const btn = document.getElementById("chat-threads-btn"); if (!c || !btn || btn.hidden || !document.querySelector("#one-list .chat-thread-item")) return false; if (document.body.dataset.rail !== "over") btn.click(); return document.body.dataset.rail === "over" && document.documentElement.scrollWidth <= window.innerWidth + 1; })()"##,
            "Phone chat composer and rail drawer",
        ),
        (
            "390,844",
            "#/settings",
            r#"(() => { const btn = document.getElementById("settings-cat-models"); if (btn) btn.click(); return (document.getElementById("main-content")?.textContent || "").includes("Models in the settings file"); })()"#,
            "Phone settings lanes panel",
        ),
    ] {
        let (w, h) = parse_viewport(viewport);
        let url = format!("http://{addr}/{route}");
        session
            .open_and_wait(&url, w, h, false, expr, state_name, DEFAULT_STATE_WAIT_TIMEOUT)
            .unwrap_or_else(|err| panic!("layout check failed for {viewport} {route}: {err}"));
    }

    drop(session);
    handle.stop();
}

#[test]
fn third_polish_pass_date_helper_lanes_and_chat_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        return;
    };

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test server");
    let addr = listener.local_addr().expect("local addr");

    let harness_html = br#"<!doctype html>
<html>
<head>
  <meta charset="utf-8">
  <link rel="stylesheet" href="/css/tokens.css">
  <link rel="stylesheet" href="/css/base.css">
  <link rel="stylesheet" href="/css/components.css">
  <link rel="stylesheet" href="/css/runs.css">
  <link rel="stylesheet" href="/css/chat.css">
  <link rel="stylesheet" href="/css/local.css">
</head>
<body>
  <template id="icon-tpl"><svg class="icon" aria-hidden="true" focusable="false"><use href=""></use></svg></template>
  <div id="mount"></div>
  <div id="result">PENDING</div>
  <script type="module" src="/harness.js"></script>
</body>
</html>"#;

    let harness_js: &'static [u8] = r##"
import { formatDateTime } from "/ui/dom.js";
import {
  laneKindExplanation,
  laneStateInfo,
  plainLaneKind,
  renderSettings,
} from "/ui/view-settings.js";
import {
  noticeIconName,
  patchChatStreaming,
  renderChat,
} from "/ui/view-chat.js";

const checks = [];
const mount = document.getElementById("mount");

// 1. Date helper: Just now, 5 min ago, Today HH:MM, Yesterday HH:MM, short date
const now = new Date(2026, 11, 4, 15, 30, 0).getTime();
const justNow = formatDateTime(now - 20 * 1000, now, "en-GB");
if (justNow !== "Just now") checks.push("expected 'Just now', got: " + justNow);

const fiveMin = formatDateTime(now - 5 * 60 * 1000, now, "en-GB");
if (fiveMin !== "5 min ago") checks.push("expected '5 min ago', got: " + fiveMin);

const earlierToday = new Date(2026, 11, 4, 14, 5, 0).getTime();
const todayStr = formatDateTime(earlierToday, now, "en-GB");
if (!todayStr.startsWith("Today ") || !todayStr.includes("14:05")) {
  checks.push("expected 'Today 14:05', got: " + todayStr);
}

const yesterdayMorning = new Date(2026, 11, 3, 9, 30, 0).getTime();
const yesterdayStr = formatDateTime(yesterdayMorning, now, "en-GB");
if (!yesterdayStr.startsWith("Yesterday ") || !yesterdayStr.includes("09:30")) {
  checks.push("expected 'Yesterday 09:30', got: " + yesterdayStr);
}

const olderSameYear = new Date(2026, 10, 12, 10, 0, 0).getTime();
const olderStr = formatDateTime(olderSameYear, now, "en-GB");
if (!olderStr || olderStr.startsWith("Today") || olderStr.startsWith("Yesterday") || olderStr.includes("2026")) {
  checks.push("expected short date without current year, got: " + olderStr);
}

const olderPrevYear = new Date(2025, 10, 12, 10, 0, 0).getTime();
const prevYearStr = formatDateTime(olderPrevYear, now, "en-GB");
if (!prevYearStr.includes("2025")) {
  checks.push("expected short date with previous year, got: " + prevYearStr);
}

// 2. Settings lanes: exact kind text, switched-off, needs_reauth + detail, plain-words explanation
for (const exact of ["Google Vertex", "OpenAI-compatible server", "Command-line tool"]) {
  if (plainLaneKind(exact) !== exact) {
    checks.push("plainLaneKind altered exact kind: " + exact + " -> " + plainLaneKind(exact));
  }
}

const offState = laneStateInfo({ enabled: false, reachable: false, needs_reauth: true });
if (!offState.disabled || offState.chipText !== "Switched off") {
  checks.push("switched off lane state wrong: " + JSON.stringify(offState));
}

const reauthState = laneStateInfo({
  enabled: true,
  reachable: false,
  needs_reauth: true,
  detail: "Run gcloud auth application-default login to sign in again.",
});
if (reauthState.chipText !== "Needs a sign-in" || !reauthState.detail.includes("gcloud")) {
  checks.push("reauth lane state wrong: " + JSON.stringify(reauthState));
}

if (laneKindExplanation("Google Vertex") !== "A model service signed in with its own tool or an API key.") {
  checks.push("wrong Vertex explanation");
}
if (laneKindExplanation("OpenAI-compatible server") !== "A model server on this or another computer.") {
  checks.push("wrong OpenAI-compatible explanation");
}
for (const service of ["Anthropic", "OpenAI", "Google Gemini"]) {
  if (laneKindExplanation(service) !== "A model service Eva can send requests to.") {
    checks.push("laneKindExplanation for " + service + " unexpected: " + laneKindExplanation(service));
  }
}
if (laneKindExplanation("Command-line tool") !== "A command-line tool Eva runs.") {
  checks.push("wrong CLI explanation");
}

renderSettings(mount, {
  lanesUnavailable: false,
  expandedLaneIds: new Set(["vertex-main", "cli-backup"]),
  lanesData: {
    lanes: [
      {
        id: "local-gpu",
        label: "Local GPU",
        kind: "OpenAI-compatible server",
        host: "127.0.0.1",
        enabled: true,
        reachable: true,
      },
      {
        id: "vertex-main",
        label: "Google Vertex",
        kind: "Google Vertex",
        enabled: true,
        reachable: false,
        needs_reauth: true,
        detail: "Run gcloud auth application-default login to sign in again.",
      },
      {
        id: "cli-backup",
        label: "CLI backup",
        kind: "Command-line tool",
        enabled: true,
        read_only: true,
        reachable: true,
      },
      {
        id: "off-lane",
        label: "Paused remote",
        kind: "OpenAI-compatible server",
        enabled: false,
        reachable: false,
      },
    ],
  },
  onThemeChange: () => {},
  onSignOut: () => {},
  onChangePolicy: () => {},
  onRetryRoute: () => {},
});

const laneRows = Array.from(mount.querySelectorAll("details.lane-row"));
if (laneRows.length !== 4) checks.push("expected 4 lane disclosure rows, got " + laneRows.length);
const offRow = laneRows[3];
if (!offRow || !offRow.classList.contains("is-disabled")) {
  checks.push("switched-off lane row missing is-disabled class");
}
if (offRow && offRow.textContent.includes("Not reachable")) {
  checks.push("switched-off lane must not show Not reachable");
}
if (offRow && !offRow.textContent.includes("Switched off")) {
  checks.push("switched-off lane missing Switched off mark");
}
const vertexRow = laneRows[1];
if (!vertexRow || !vertexRow.textContent.includes("Needs a sign-in") || !vertexRow.textContent.includes("gcloud auth")) {
  checks.push("needs_reauth lane missing Needs a sign-in or detail");
}
if (!vertexRow || !vertexRow.textContent.includes("A model service signed in with its own tool or an API key.")) {
  checks.push("opened Vertex lane missing explanation");
}

// 3. Chat: needs_approval notice, stopped/cut-off + Continue, reserved-height live progress line
if (noticeIconName("needs_approval") !== "notice-approval") {
  checks.push("needs_approval should map to notice-approval icon");
}

let openedApprovals = 0;
let continuedMsg = null;
renderChat(mount, {
  loading: false,
  error: "",
  dots: [{ id: "eva", name: "Eva", enabled: true }],
  activeDotId: "eva",
  threads: [],
  hasDefaultMessages: false,
  activeThreadId: "t1",
  newDraft: false,
  creatingThread: false,
  messages: [
    {
      id: "m1",
      sender: "assistant",
      content: "I prepared the action.",
      stopped: true,
      notices: [
        { kind: "needs_approval", text: "Waiting for your OK before sending." },
      ],
    },
    {
      id: "m2",
      sender: "assistant",
      content: "Partial reply...",
      cutOff: true,
    },
  ],
  approvals: [
    { id: "ap-1", title: "Approve action", status: "pending", body: "Ready to run." },
  ],
  runsData: null,
  streaming: { activityText: "Reading a file", text: "" },
  draft: "",
  decidingApprovalId: "",
  confirmingApproval: null,
  approvalErrors: {},
  onSelectDot: () => {},
  onSelectThread: () => {},
  onNewThread: () => {},
  onOpenBringChat: () => {},
  onDraftChange: () => {},
  onSend: () => {},
  onStop: () => {},
  onContinue: (m) => { continuedMsg = m; },
  onOpenApprovals: () => { openedApprovals += 1; },
  onRequestConfirmApproval: () => {},
  onCancelConfirmApproval: () => {},
  onConfirmDecideApproval: () => {},
  onRetry: () => {},
});

const approvalNotice = mount.querySelector('li[data-notice-kind="needs_approval"]');
if (!approvalNotice) {
  checks.push("missing needs_approval notice item");
} else {
  const useHref = approvalNotice.querySelector("use")?.getAttribute("href");
  if (useHref !== "#i-notice-approval") checks.push("wrong needs_approval icon href: " + useHref);
  const openBtn = approvalNotice.querySelector(".chat-notice-link");
  if (!openBtn || openBtn.textContent !== "Open approvals") {
    checks.push("missing Open approvals link when approvals are pending");
  } else {
    openBtn.click();
    if (openedApprovals !== 1) checks.push("Open approvals click did not invoke handler");
  }
}

const statuses = Array.from(mount.querySelectorAll(".chat-msg-status-text")).map((n) => n.textContent);
if (!statuses.includes("Stopped") || !statuses.includes("Cut off")) {
  checks.push("missing Stopped / Cut off markers: " + JSON.stringify(statuses));
}

const liveEl = mount.querySelector(".chat-activity-live");
const hBefore = liveEl ? Math.round(liveEl.getBoundingClientRect().height) : 0;
const patched = patchChatStreaming({
  activityText: "Switching to the next model with a very long status description that must stay on one calm line",
  text: "",
});
const hAfter = liveEl ? Math.round(liveEl.getBoundingClientRect().height) : 0;
if (!patched) checks.push("patchChatStreaming returned false");
if (!hBefore || hBefore !== hAfter) {
  checks.push("live progress height jumped: " + hBefore + " -> " + hAfter);
}

// Re-render without pending approvals and without streaming: Open approvals link hides, Continue works
renderChat(mount, {
  loading: false,
  error: "",
  dots: [{ id: "eva", name: "Eva", enabled: true }],
  activeDotId: "eva",
  threads: [],
  hasDefaultMessages: false,
  activeThreadId: "t1",
  newDraft: false,
  creatingThread: false,
  messages: [
    {
      id: "m1",
      sender: "assistant",
      content: "I prepared the action.",
      stopped: true,
      notices: [
        { kind: "needs_approval", text: "Waiting for your OK before sending." },
      ],
    },
  ],
  approvals: [],
  runsData: null,
  streaming: null,
  draft: "",
  decidingApprovalId: "",
  confirmingApproval: null,
  approvalErrors: {},
  onSelectDot: () => {},
  onSelectThread: () => {},
  onNewThread: () => {},
  onOpenBringChat: () => {},
  onDraftChange: () => {},
  onSend: () => {},
  onStop: () => {},
  onContinue: (m) => { continuedMsg = m; },
  onOpenApprovals: () => {},
  onRequestConfirmApproval: () => {},
  onCancelConfirmApproval: () => {},
  onConfirmDecideApproval: () => {},
  onRetry: () => {},
});

if (mount.querySelector(".chat-notice-link")) {
  checks.push("Open approvals link should be omitted when no approvals are pending");
}
const contBtn = mount.querySelector(".chat-continue-btn");
if (!contBtn || contBtn.disabled) {
  checks.push("Continue button missing or unexpectedly disabled");
} else {
  contBtn.click();
  if (!continuedMsg || continuedMsg.id !== "m1") {
    checks.push("Continue click did not call onContinue");
  }
}

document.getElementById("result").textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
"##.as_bytes();

    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = std::sync::Arc::clone(&stop);
    let server_thread = thread::spawn(move || {
        while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else { break };
            if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                continue;
            }
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
            }
            let target = req_line.split_whitespace().nth(1).unwrap_or("/");
            let (status, ct, body): (&str, &str, &[u8]) = match target {
                "/harness.html" => ("200 OK", "text/html; charset=utf-8", harness_html),
                "/harness.js" => ("200 OK", "application/javascript; charset=utf-8", harness_js),
                other => match eva_web::asset(other) {
                    Some(a) => ("200 OK", a.content_type, a.bytes),
                    None => ("404 Not Found", "text/plain; charset=utf-8", b"Not found"),
                },
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                eva_web::CSP
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(body);
            let _ = stream.flush();
        }
    });
    wait_for_http_ready(addr, "/harness.html", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("third polish pass harness server ready");

    let url = format!("http://{addr}/harness.html");
    let mut session = launch_cdp_session(browser_bin);
    let result = session
        .open_and_wait(
            &url,
            1280,
            800,
            false,
            r#"(() => { const t = document.getElementById("result")?.textContent || ""; return t && t !== "PENDING" ? t : ""; })()"#,
            "third polish pass #result settled",
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .expect("third polish pass harness");
    drop(session);

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();

    assert_eq!(
        result.as_str(),
        Some("PASS"),
        "third polish pass headless test failed: {result}"
    );
}

#[test]
fn preview_desktop_and_phone_light_and_dark_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        return;
    };

    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();
    let mut session = launch_cdp_session(browser_bin);

    for (viewport, dark, route) in [
        ("1280,800", false, "#/"),
        ("1280,800", true, "#/"),
        ("1280,800", false, "#/runs"),
        ("1280,800", true, "#/runs"),
        ("1280,800", false, "#/settings"),
        ("1280,800", true, "#/settings"),
        ("390,844", false, "#/"),
        ("390,844", true, "#/"),
        ("390,844", false, "#/runs"),
        ("390,844", true, "#/runs"),
        ("390,844", false, "#/settings"),
        ("390,844", true, "#/settings"),
    ] {
        let (w, h) = parse_viewport(viewport);
        let url = format!("http://{addr}/{route}");
        let (expr, state_name) = match route {
            "#/runs" => (
                r#"Boolean(document.querySelector(".row.run-row") && document.querySelector(".row-end.run-row-state"))"#,
                "Runs rows and state chips",
            ),
            "#/settings" => (
                r#"(() => {
                    const t = document.getElementById("main-content")?.textContent || "";
                    return t.includes("Google Vertex")
                        && t.includes("OpenAI-compatible server")
                        && t.includes("Command-line tool")
                        && t.includes("Switched off")
                        && t.includes("Needs a sign-in");
                })()"#,
                "Settings lane kinds and status marks",
            ),
            _ => (
                r#"Boolean(document.getElementById("chat-approvals") && document.getElementById("i-notice-approval"))"#,
                "Chat approvals target and approval sprite",
            ),
        };
        session
            .open_and_wait(&url, w, h, dark, expr, state_name, DEFAULT_STATE_WAIT_TIMEOUT)
            .unwrap_or_else(|err| panic!("preview render failed for {viewport} dark={dark} {route}: {err}"));
    }

    drop(session);
    handle.stop();
}

struct RecordingProxy {
    addr: SocketAddr,
    requests: std::sync::Arc<std::sync::Mutex<Vec<(String, String, u16)>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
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
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let reqs_bg = requests.clone();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let script_path_owned = injected_script_path.map(str::to_string);
        let script_body_owned = script_body;

        let join = thread::spawn(move || {
            while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                let Ok((mut client, _)) = listener.accept() else {
                    break;
                };
                if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let reqs_c = reqs_bg.clone();
                let sp = script_path_owned.clone();
                let sb = script_body_owned.clone();
                thread::spawn(move || {
                    let _ = handle_proxy_conn(
                        &mut client,
                        upstream,
                        &reqs_c,
                        sp.as_deref(),
                        sb.as_deref(),
                    );
                });
            }
        });

        let proxy = Self {
            addr,
            requests,
            stop,
            join: Some(join),
        };
        wait_for_http_ready(proxy.addr, "/index.html", DEFAULT_SERVER_READY_TIMEOUT)
            .expect("recording proxy ready");
        proxy.take_requests();
        proxy
    }

    fn take_requests(&self) -> Vec<(String, String, u16)> {
        let mut g = self.requests.lock().unwrap();
        std::mem::take(&mut *g)
    }

    fn stop(mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn handle_proxy_conn(
    client: &mut TcpStream,
    upstream: SocketAddr,
    requests: &std::sync::Arc<std::sync::Mutex<Vec<(String, String, u16)>>>,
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

    let mut raw = Vec::new();
    up.read_to_end(&mut raw)?;
    let Some(sep) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return Ok(());
    };
    let head_str = String::from_utf8_lossy(&raw[..sep]).to_string();
    let mut body = raw[sep + 4..].to_vec();
    let status_code: u16 = head_str
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    requests.lock().unwrap().push((method, target.clone(), status_code));

    if let Some(sp) = injected_script_path {
        if (target == "/" || target == "/index.html") && status_code == 200 {
            let html = String::from_utf8_lossy(&body);
            let tag = format!("    <script type=\"module\" src=\"{sp}\"></script>\n  </body>");
            let modified = html.replacen("  </body>", &tag, 1);
            body = modified.into_bytes();
            let mut out_head = String::new();
            for (idx, line) in head_str.lines().enumerate() {
                if idx == 0 {
                    out_head.push_str(line);
                    out_head.push_str("\r\n");
                    continue;
                }
                if line.to_ascii_lowercase().starts_with("content-length:") {
                    continue;
                }
                out_head.push_str(line);
                out_head.push_str("\r\n");
            }
            out_head.push_str(&format!("Content-Length: {}\r\n\r\n", body.len()));
            client.write_all(out_head.as_bytes())?;
            client.write_all(&body)?;
            client.flush()?;
            return Ok(());
        }
    }

    client.write_all(&raw)?;
    client.flush()?;
    Ok(())
}

#[test]
fn walkthrough_every_view_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!(
            "Skipping walkthrough_every_view_in_headless_browser: no headless browser installed"
        );
        return;
    };

    let handle = spawn_preview_ready(PreviewScenario::Default);

    let driver_js = r##"
const issues = [];
const visitedSteps = [];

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

const origFetch = window.fetch.bind(window);
window.fetch = async (...args) => {
  const url = typeof args[0] === "string" ? args[0] : (args[0] && args[0].url) || "";
  try {
    const resp = await origFetch(...args);
    if (!resp.ok && !(resp.status === 404 && url.endsWith("/api/local/update-status"))) {
      issues.push("failed fetch " + resp.status + " " + url);
    }
    return resp;
  } catch (err) {
    if (!(err && err.name === "AbortError")) {
      issues.push("fetch error " + url + ": " + String(err));
    }
    throw err;
  }
};

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(predicate, label, timeoutMs = 25000) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    const val = predicate();
    if (val) return val;
    await sleep(30);
  }
  issues.push("timeout waiting for: " + label);
  return null;
}

function isVisible(el) {
  if (!el || !el.isConnected) return false;
  if (el.closest("[hidden]")) return false;
  const dlg = el.closest("dialog");
  if (dlg && !dlg.open) return false;
  const style = getComputedStyle(el);
  if (style.display === "none" || style.visibility === "hidden") return false;
  return true;
}

function accessibleName(el) {
  const ariaLabel = (el.getAttribute("aria-label") || "").trim();
  if (ariaLabel) return ariaLabel;
  const labelledBy = (el.getAttribute("aria-labelledby") || "").trim();
  if (labelledBy) {
    const parts = labelledBy
      .split(/\s+/)
      .map((id) => document.getElementById(id))
      .filter(Boolean)
      .map((n) => (n.textContent || "").trim())
      .filter(Boolean);
    if (parts.length) return parts.join(" ");
  }
  const title = (el.getAttribute("title") || "").trim();
  if (title) return title;
  return (el.textContent || "").replace(/\s+/g, " ").trim();
}

function isInsideScrollableX(el) {
  let cur = el.parentElement;
  while (cur && cur !== document.body && cur !== document.documentElement) {
    const ox = getComputedStyle(cur).overflowX;
    if (ox === "auto" || ox === "scroll") return true;
    cur = cur.parentElement;
  }
  return false;
}

function auditView(stepName) {
  visitedSteps.push(stepName);
  const isPhone = window.innerWidth <= 420;

  // 1. Exactly one visible h1
  const visibleH1s = Array.from(document.querySelectorAll("h1")).filter(isVisible);
  if (visibleH1s.length !== 1) {
    issues.push(stepName + ": expected 1 visible h1, found " + visibleH1s.length);
  } else if (!(visibleH1s[0].textContent || "").trim()) {
    issues.push(stepName + ": visible h1 is empty");
  }

  // 2. Every visible button and link has an accessible name
  for (const ctrl of document.querySelectorAll("button, a[href]")) {
    if (!isVisible(ctrl)) continue;
    const rect = ctrl.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) continue;
    if (!accessibleName(ctrl)) {
      issues.push(stepName + ": control without accessible name: " + ctrl.outerHTML.slice(0, 120));
    }
  }

  // 3. No visible button has clipped text
  for (const btn of document.querySelectorAll("button")) {
    if (!isVisible(btn)) continue;
    if (btn.classList.contains("sr-only")) continue;
    const rect = btn.getBoundingClientRect();
    if (rect.width === 0 || rect.height === 0) continue;
    if (btn.scrollWidth > btn.clientWidth + 1) {
      issues.push(
        stepName +
          ": button horizontally clipped (" +
          btn.scrollWidth +
          " > " +
          btn.clientWidth +
          "): " +
          accessibleName(btn),
      );
    }
    if (btn.scrollHeight > btn.clientHeight + 1) {
      issues.push(
        stepName +
          ": button vertically clipped (" +
          btn.scrollHeight +
          " > " +
          btn.clientHeight +
          "): " +
          accessibleName(btn),
      );
    }
    for (const child of btn.querySelectorAll("span")) {
      if (!isVisible(child)) continue;
      if (child.classList.contains("chat-thread-title")) continue;
      const cr = child.getBoundingClientRect();
      if (cr.width === 0 || cr.height === 0) continue;
      const cs = getComputedStyle(child);
      if (
        (cs.overflowX === "hidden" || cs.overflowX === "clip") &&
        child.scrollWidth > child.clientWidth + 1
      ) {
        issues.push(
          stepName +
            ": button label clipped (" +
            child.scrollWidth +
            " > " +
            child.clientWidth +
            "): " +
            accessibleName(btn),
        );
      }
    }
  }

  // 4. Phone viewport horizontal overflow check
  if (isPhone) {
    const vw = window.innerWidth;
    if (document.documentElement.scrollWidth > vw + 1) {
      issues.push(
        stepName + ": document scrollWidth " + document.documentElement.scrollWidth + " > viewport " + vw,
      );
    }
    for (const node of document.body.querySelectorAll("*")) {
      if (!isVisible(node)) continue;
      if (node.classList.contains("sr-only") || node.classList.contains("skip-link")) continue;
      const tag = node.tagName.toLowerCase();
      if (["svg", "use", "path", "line", "circle", "rect", "polygon", "polyline", "template", "script", "style"].includes(tag)) {
        continue;
      }
      if (isInsideScrollableX(node)) continue;
      const r = node.getBoundingClientRect();
      if (r.width === 0 || r.height === 0) continue;
      if (r.right > vw + 1 || r.width > vw + 1) {
        issues.push(
          stepName +
            ": element wider than phone viewport (" +
            Math.round(r.width) +
            "px, right=" +
            Math.round(r.right) +
            ", vw=" +
            vw +
            "): <" +
            tag +
            " class=\"" +
            (node.className || "") +
            "\">",
        );
        break;
      }
    }
  }
}

async function runWalkthrough() {
  try {
    const isPhone = window.innerWidth <= 860;

    // 1. Chat view
    await waitFor(
      () => document.querySelector("#main-content h1") && document.querySelector("#chat-input"),
      "chat main heading and composer",
    );
    await waitFor(
      () => document.querySelector('#one-list .chat-thread-item[data-live="needs"]'),
      "Needs you items in #one-list",
    );
    auditView("chat");

    // Verify waiting items count only pending records (excluding expired harness_tool)
    const needsItems = document.querySelectorAll('#one-list .chat-thread-item[data-live="needs"]');
    if (needsItems.length !== 3) {
      issues.push("expected 3 Needs you items in #one-list, got " + needsItems.length);
    }
    const needsHeading = (document.querySelector("#one-list .list-day.is-asks")?.textContent || "").trim();
    if (!needsHeading.includes("Needs you") || !needsHeading.includes("3")) {
      issues.push("unexpected Needs you heading: " + needsHeading);
    }
    if (isPhone) {
      const threadsBadge = document.getElementById("chat-threads-badge");
      if (!threadsBadge || threadsBadge.hidden || threadsBadge.textContent.trim() !== "3 need you") {
        issues.push("expected #chat-threads-badge to say '3 need you', got: " + threadsBadge?.textContent);
      }
    }

    // Verify stale / expired harness_tool cards do not appear at top of Chat
    if (document.querySelector('#chat-approvals .approval-card[data-approval-kind="harness_tool"]')) {
      issues.push("harness_tool approval appeared at top of Chat");
    }

    if (isPhone) {
      const threadsBtn = await waitFor(
        () => {
          const b = document.getElementById("chat-threads-btn");
          return b && !b.hidden ? b : null;
        },
        "phone Chats button",
      );
      if (threadsBtn) {
        threadsBtn.click();
        await waitFor(
          () => document.body.dataset.rail === "over" && document.querySelector("#one-list .chat-thread-item"),
          "phone rail drawer",
        );
        await sleep(50);
        auditView("chat-phone-sheet");

        const otherThread =
          document.querySelector("#one-list .chat-thread-row[data-chat-id] .chat-thread-item:not(.is-active)") ||
          document.querySelector("#one-list .chat-thread-row[data-chat-id] .chat-thread-item");
        if (otherThread) {
          otherThread.click();
          await waitFor(() => document.body.dataset.rail === "away", "phone rail drawer close");
          await waitFor(() => document.querySelector(".chat-msg"), "thread messages");
          await sleep(50);
          auditView("chat-thread-open");
        }
      }
    } else {
      const otherThread = await waitFor(
        () =>
          document.querySelector("#one-list .chat-thread-row[data-chat-id] .chat-thread-item:not(.is-active)") ||
          document.querySelector("#one-list .chat-thread-row[data-chat-id] .chat-thread-item"),
        "desktop chat thread item",
      );
      if (otherThread) {
        otherThread.click();
        await waitFor(() => document.querySelector(".chat-msg"), "desktop thread messages");
        await sleep(50);
        auditView("chat-thread-open");
      }
    }

    // 2. Runs list (reached via Search) + open a run detail
    if (document.body.dataset.rail === "away") {
      document.getElementById("chat-threads-btn").click();
      await waitFor(() => document.body.dataset.rail === "over", "phone drawer for Search");
    }
    document.getElementById("cmd-palette-btn").click();
    await waitFor(() => document.getElementById("cmd-palette")?.open, "Search dialog open");
    const searchInput = document.getElementById("cmd-palette-input");
    searchInput.value = "Runs";
    searchInput.dispatchEvent(new Event("input", { bubbles: true }));
    await waitFor(
      () => document.getElementById("cmd-opt-view-runs")?.getAttribute("aria-selected") === "true",
      "Search selected Runs",
    );
    searchInput.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return !document.getElementById("cmd-palette")?.open && h1 && h1.textContent.trim() === "Runs" && document.querySelector(".run-row");
      },
      "Runs heading and rows",
    );
    if (isPhone && document.body.dataset.rail === "over") {
      issues.push("runs: rail drawer stayed open over page after navigating via Search");
    }
    await sleep(50);
    auditView("runs");

    const firstRun = document.querySelector(".run-row");
    if (firstRun) {
      firstRun.click();
      await waitFor(() => document.querySelector(".timeline"), "run detail timeline");
      await sleep(50);
      auditView("run-detail");
    }

    // 2b. Routines + open a routine row
    window.location.hash = "#/routines";
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return h1 && h1.textContent.trim() === "Routines" && document.querySelector(".routine-card");
      },
      "Routines heading and cards",
    );
    await sleep(50);
    auditView("routines");

    const firstRoutineToggle = document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-toggle');
    if (firstRoutineToggle) {
      firstRoutineToggle.click();
      await waitFor(
        () => document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-run-item'),
        "opened routine row runs",
      );
      await sleep(50);
      auditView("routines-row-open");
    }

    // 3. This computer
    window.location.hash = "#/computer";
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return h1 && h1.textContent.trim() === "This computer" && document.querySelector(".panel");
      },
      "This computer heading",
    );
    await sleep(50);
    auditView("computer");

    // 4. Models
    window.location.hash = "#/models";
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return h1 && h1.textContent.trim() === "Models" && document.querySelector("#models-defaults")
          && document.querySelector('.models-accounts a[href="#/models?tab=local"]');
      },
      "Models heading",
    );
    await sleep(50);
    auditView("models");

    // 4b. Packs + open a pack plan
    window.location.hash = "#/packs";
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return h1 && h1.textContent.trim() === "What do you want to use Eva for?" && document.querySelector(".pack-card");
      },
      "Packs heading and cards",
    );
    await sleep(50);
    auditView("packs");

    // Verify calmer Packs layout: single middle-dot needs line, no size-stating needs phrase, mark+text state, existing_server copy
    const codingCard = document.querySelector('.pack-card[data-pack-id="coding-helper"]');
    if (codingCard) {
      const needsLine = codingCard.querySelector(".pack-needs-line");
      if (!needsLine || !needsLine.textContent.includes(" · ")) {
        issues.push("coding-helper missing single middle-dot needs line");
      }
      if ((codingCard.textContent || "").includes("About 5 GB of disk")) {
        issues.push("coding-helper still showed size-stating needs phrase alongside plan size");
      }
      if (!codingCard.querySelector(".pack-state .mark")) {
        issues.push("coding-helper missing mark+text pack state");
      }
      if (codingCard.querySelector(".pack-card-head .chip")) {
        issues.push("coding-helper header still renders grey pills");
      }
    }
    const dailyCard = document.querySelector('.pack-card[data-pack-id="daily-helper"]');
    if (dailyCard) {
      const txt = dailyCard.textContent || "";
      if (!txt.includes("Uses the model already answering here: Ollama · qwen2.5-coder:14b")) {
        issues.push("daily-helper missing existing_server message");
      }
      if (!dailyCard.querySelector(".pack-own-model-btn")) {
        issues.push("daily-helper missing 'Download this pack's own model instead' button");
      }
    }

    const viewPlanBtn = document.querySelector('.pack-card[data-pack-id="coding-helper"] .pack-card-foot button');
    if (viewPlanBtn) {
      viewPlanBtn.click();
      await waitFor(() => document.querySelector('.pack-card[data-pack-id="coding-helper"] .pack-steps-list'), "opened pack plan");
      await sleep(50);
      auditView("packs-plan-open");
    }

    // 5. Computers
    window.location.hash = "#/machines";
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return h1 && h1.textContent.trim() === "Computers" && document.querySelector(".machine-card");
      },
      "Computers heading",
    );
    await sleep(50);
    auditView("machines");

    // 6. Plugins + open a plugin row
    window.location.hash = "#/plugins";
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return h1 && h1.textContent.trim() === "Plugins" && document.querySelector("details.disclosure-row");
      },
      "Plugins heading and rows",
    );
    await sleep(50);
    auditView("plugins");

    const pluginSummary = document.querySelector("details.disclosure-row > summary");
    if (pluginSummary) {
      pluginSummary.click();
      await waitFor(() => document.querySelector("details.disclosure-row[open]"), "opened plugin row");
      await sleep(50);
      auditView("plugins-row-open");
    }

    // 7. Settings + open a lane row
    window.location.hash = "#/settings";
    await waitFor(
      () => {
        const h1 = document.querySelector("#main-content h1");
        return h1 && h1.textContent.trim() === "Settings" && document.querySelector("details.lane-row");
      },
      "Settings heading and lane rows",
    );
    await sleep(50);
    auditView("settings");

    const laneSummary = document.querySelector("details.lane-row > summary");
    if (laneSummary) {
      laneSummary.click();
      await waitFor(() => document.querySelector("details.lane-row[open]"), "opened lane row");
      await sleep(50);
      auditView("settings-lane-open");
    }
  } catch (err) {
    issues.push("driver exception: " + String(err && err.stack ? err.stack : err));
  }

  const out = document.createElement("div");
  out.id = "walkthrough-result";
  out.hidden = true;
  out.textContent = issues.length
    ? "FAIL: " + issues.join(" | ")
    : "PASS:" + visitedSteps.join(",");
  document.body.append(out);
}

runWalkthrough();
"##;

    let proxy = RecordingProxy::start(
        handle.addr(),
        Some("/walkthrough-driver.js"),
        Some(driver_js.to_string()),
    );

    let mut session = launch_cdp_session(browser_bin);
    for (viewport, dark) in [
        ("1280,800", false),
        ("1280,800", true),
        ("390,844", false),
        ("390,844", true),
    ] {
        let (w, h) = parse_viewport(viewport);
        proxy.take_requests();
        let url = format!("http://{}/#/", proxy.addr);
        let result_val = session
            .open_and_wait(
                &url,
                w,
                h,
                dark,
                r#"document.getElementById("walkthrough-result")?.textContent || """#,
                "walkthrough-result settled",
                Duration::from_secs(60),
            )
            .unwrap_or_else(|err| panic!("walkthrough failed for {viewport} dark={dark}: {err}"));
        let result = result_val.as_str().unwrap_or("");

        let recorded = proxy.take_requests();
        let failed_reqs: Vec<_> = recorded
            .iter()
            .filter(|(_, path, status)| {
                !(*path == "/api/local/update-status" && *status == 404)
                    && (*status >= 400 || *status == 0)
            })
            .collect();
        assert!(
            failed_reqs.is_empty(),
            "failed HTTP requests on {viewport} dark={dark}: {failed_reqs:?}"
        );

        assert!(
            result.starts_with("PASS:"),
            "walkthrough failed for {viewport} dark={dark}: {result}"
        );
        let expected_steps: &[&str] = if viewport.starts_with("390") {
            &[
                "chat",
                "chat-phone-sheet",
                "chat-thread-open",
                "runs",
                "run-detail",
                "routines",
                "routines-row-open",
                "computer",
                "models",
                "packs",
                "packs-plan-open",
                "machines",
                "plugins",
                "plugins-row-open",
                "settings",
                "settings-lane-open",
            ]
        } else {
            &[
                "chat",
                "chat-thread-open",
                "runs",
                "run-detail",
                "routines",
                "routines-row-open",
                "computer",
                "models",
                "packs",
                "packs-plan-open",
                "machines",
                "plugins",
                "plugins-row-open",
                "settings",
                "settings-lane-open",
            ]
        };
        let actual_steps: Vec<&str> = result
            .strip_prefix("PASS:")
            .unwrap()
            .split(',')
            .collect();
        assert_eq!(
            actual_steps, expected_steps,
            "walkthrough did not visit all expected steps for {viewport} dark={dark}"
        );
    }
    drop(session);
    proxy.stop();
    handle.stop();
}

#[test]
fn per_view_loading_cost_audit_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!(
            "Skipping per_view_loading_cost_audit_in_headless_browser: no headless browser installed"
        );
        return;
    };

    let handle = spawn_preview_ready(PreviewScenario::Default);
    let proxy = RecordingProxy::start(handle.addr(), None, None);
    let mut session = launch_cdp_session(browser_bin);

    let views = [
        // The side bar asks for other computers once it stands. That request belongs to this page.
        (
            "#/",
            "Chat",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "Chat" && Boolean(document.getElementById("chat-input")) && Boolean(document.querySelector('.approval-card[data-approval-status="pending"]')) && performance.getEntriesByType("resource").some(r => r.name.includes("/api/local/other-evas"))"##,
        ),
        (
            "#/runs",
            "Runs",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "Runs" && Boolean(document.querySelector(".run-row"))"##,
        ),
        (
            "#/routines",
            "Routines",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "Routines" && Boolean(document.querySelector(".routine-card"))"##,
        ),
        (
            "#/computer",
            "This computer",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "This computer" && Boolean(document.querySelector(".panel")) && !document.querySelector(".skeleton")"##,
        ),
        (
            "#/models",
            "Models",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "Models" && Boolean(document.querySelector("#models-defaults") && document.querySelector('.models-accounts a[href="#/models?tab=local"]'))"##,
        ),
        (
            "#/machines",
            "Computers",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "Computers" && Boolean(document.querySelector(".machine-card"))"##,
        ),
        (
            "#/plugins",
            "Plugins",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "Plugins" && Boolean(document.querySelector("details.disclosure-row"))"##,
        ),
        (
            "#/settings",
            "Settings",
            r##"document.querySelector("#main-content h1")?.textContent.trim() === "Settings" && Boolean(document.querySelector("details.lane-row"))"##,
        ),
    ];

    for (route, label, ready_expr) in views {
        // A late request of the view before must not count for this one.
        session
            .navigate_and_wait_dom_ready("about:blank", std::time::Instant::now() + DEFAULT_STATE_WAIT_TIMEOUT, "leave the view before")
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        proxy.take_requests();
        let url = format!("http://{}/{route}", proxy.addr);
        session
            .open_and_wait(
                &url,
                1280,
                800,
                false,
                ready_expr,
                &format!("{label} view settled"),
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap_or_else(|err| panic!("loading cost audit failed for {label} ({route}): {err}"));
        let api_reqs: Vec<String> = proxy
            .take_requests()
            .into_iter()
            .filter(|(_, path, _)| path.starts_with("/api/"))
            .map(|(m, p, s)| format!("{m} {p} ({s})"))
            .collect();
        eprintln!("[loading-cost] {label} ({route}): {api_reqs:?}");

        let has = |needle: &str| api_reqs.iter().any(|r| r.contains(needle));
        match route {
            "#/" => {
                assert!(!has("/api/runs"), "Chat should not fetch /api/runs: {api_reqs:?}");
                assert!(!has("/api/local/hardware"), "Chat should not fetch hardware: {api_reqs:?}");
                assert!(
                    !has("/api/local/recommendation"),
                    "Non-empty Chat should not fetch recommendation: {api_reqs:?}"
                );
                assert!(
                    !has("/api/local/machines"),
                    "Non-empty Chat should not fetch machines: {api_reqs:?}"
                );
                assert!(!has("/api/local/plugins"), "Chat should not fetch plugins: {api_reqs:?}");
                assert!(!has("/api/local/kits"), "Chat should not fetch kits: {api_reqs:?}");
            }
            "#/runs" => {
                assert!(!has("/api/approvals"), "Runs should not fetch approvals: {api_reqs:?}");
                // The shell reads the computer's safety level once on load (for the Turbo notice), what is
                // known of the other computers, and the saved project names for the side list and Search.
                // Nothing else local (and never the slow folder-suggestion scan).
                let others = api_reqs.iter().filter(|r| r.contains("/api/local/other-evas?seen=0 ")).count();
                assert!(others <= 1, "The other computers are asked for once: {api_reqs:?}");
                assert!(
                    !api_reqs.iter().any(|r| r.contains("/api/local/")
                        && !r.contains("/api/local/work-level")
                        && !r.contains("/api/local/other-evas?seen=")
                        && !r.contains("/api/local/projects?suggestions=0")),
                    "Runs should not fetch /api/local/* beyond the safety level, other computers and saved project names: {api_reqs:?}"
                );
            }
            "#/routines" => {
                assert!(!has("/api/approvals"), "Routines should not fetch approvals: {api_reqs:?}");
                assert!(!has("/api/runs"), "Routines should not fetch runs: {api_reqs:?}");
                assert!(has("/api/routines/custom"), "Routines should fetch /api/routines/custom: {api_reqs:?}");
            }
            "#/computer" => {
                assert!(!has("/api/approvals"), "This computer should not fetch approvals: {api_reqs:?}");
                assert!(!has("/api/runs"), "This computer should not fetch runs: {api_reqs:?}");
                assert!(!has("/api/local/models"), "This computer should not fetch models: {api_reqs:?}");
            }
            "#/models" => {
                assert!(!has("/api/approvals"), "Models should not fetch approvals: {api_reqs:?}");
                assert!(!has("/api/runs"), "Models should not fetch runs: {api_reqs:?}");
                assert!(!has("/api/local/hardware"), "Models should not fetch hardware: {api_reqs:?}");
            }
            "#/machines" => {
                assert!(!has("/api/approvals"), "Machines should not fetch approvals: {api_reqs:?}");
                assert!(!has("/api/runs"), "Machines should not fetch runs: {api_reqs:?}");
            }
            "#/plugins" => {
                assert!(!has("/api/approvals"), "Plugins should not fetch approvals: {api_reqs:?}");
                assert!(!has("/api/runs"), "Plugins should not fetch runs: {api_reqs:?}");
                assert!(!has("/api/local/kits"), "Plugins tab should not eagerly fetch kits: {api_reqs:?}");
            }
            "#/settings" => {
                assert!(!has("/api/approvals"), "Settings should not fetch approvals: {api_reqs:?}");
                assert!(!has("/api/runs"), "Settings should not fetch runs: {api_reqs:?}");
            }
            _ => {}
        }
    }
    drop(session);
    proxy.stop();
    handle.stop();
}

#[test]
fn first_run_welcome_no_model_and_signin_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!(
            "Skipping first_run_welcome_no_model_and_signin_in_headless_browser: no headless browser installed"
        );
        return;
    };

    // Mock server with a separate browser driver per sign-in mode.
    // Scenario A: empty install with no reachable lanes -> welcome + no-model bar + composer usable + send dismisses welcome.
    // Scenario B: auth enforced -> sign-in page copy, command box, show/hide toggle, wrong token (401), server error, valid token.
    // Scenario D ("pair"): auth enforced and the page is opened with a link from `eva connect`
    // (`#pair=<code>`) -> the code leaves the address at once, one click connects, a used link
    // says so in plain words, and a link or code pasted into the sign-in box works too.
    const GOOD_PAIR_CODE: &str = "0123456789abcdef0123456789abcdef";
    const USED_PAIR_CODE: &str = "ffffffffffffffffffffffffffffffff";
    // A sign-in token someone set by hand that happens to look like a one-time code.
    const HAND_SET_TOKEN: &str = "abcdefabcdefabcdefabcdefabcdefab";
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
    let addr = listener.local_addr().unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = stop.clone();
    let mode = std::sync::Arc::new(std::sync::Mutex::new(String::from("fresh-no-model")));
    let mode_bg = mode.clone();
    let chat_posts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let chat_posts_bg = chat_posts.clone();
    // Every claim the page sent: its Authorization header (must be empty) and its JSON body.
    let claims = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new()));
    let claims_bg = claims.clone();

    let driver_a = r##"
const checks = [];
// Hold the optional recommendation until someone has opened the panel
// and started typing. A welcome card can be interactive before its data arrives.
const actualFetch = window.fetch;
let release;
const resume = new Promise(resolve => { release = resolve; });
let waiting = false;
window.fetch = async (...args) => {
  const response = await actualFetch(...args);
  if (new URL(response.url).pathname === "/api/local/recommendation" &&
      !location.hash.includes("first-steps")) {
    waiting = true;
    await resume;
  }
  return response;
};
function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }
async function waitFor(fn, label, ms = 25000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = fn();
    if (v) return v;
    await sleep(30);
  }
  checks.push("timeout: " + label);
  return null;
}

(async () => {
  const firstStepOrWelcome = await waitFor(
    () => document.getElementById("first-steps-skip") || document.getElementById("chat-welcome"),
    "first steps or welcome card",
  );
  if (firstStepOrWelcome && firstStepOrWelcome.id === "first-steps-skip") {
    firstStepOrWelcome.click();
  }
  await waitFor(() => document.getElementById("chat-welcome"), "welcome card");
  await waitFor(() => waiting, "delayed recommendation");
  const options = document.querySelector("#chat-welcome .chat-setup-more");
  if (options?.getAttribute("aria-busy") !== "true") checks.push("setup check not marked pending");
  const editor = document.getElementById("chat-input");
  if (!editor || editor.disabled) checks.push("cannot write during setup checks");
  if (options) options.open = true;
  if (editor) {
    editor.focus();
    editor.value = "Draft before the computer check";
    editor.dispatchEvent(new Event("input", { bubbles: true }));
  }
  release();
  await waitFor(() => {
    const setup = document.querySelector("#chat-welcome .chat-setup-more");
    return setup && setup.getAttribute("aria-busy") === "false";
  }, "local setup checks finished");
  if (!document.querySelector("#chat-welcome .chat-setup-more[open]")) checks.push("setup options folded during loading");
  if (document.getElementById("chat-input")?.value !== "Draft before the computer check")
    checks.push("background check replaced draft");
  const welcome = document.getElementById("chat-welcome");
  if (!welcome) {
    checks.push("missing #chat-welcome");
  } else {
    const text = welcome.textContent || "";
    if (!text.includes("No model answers yet")) checks.push("missing no-model welcome step");
    if (!text.includes("This computer can run Qwen 2.5 Coder 14B (Q4)")) checks.push("missing suggested model step");
    if (!text.includes("Attach another computer")) checks.push("missing machines step");
    if (!welcome.querySelector('a[href="#/models"]')) checks.push("missing link to Models");
    if (!welcome.querySelector('a[href="#/machines"]')) checks.push("missing link to Machines");
    if (!welcome.querySelector('a[href="#/settings"]')) checks.push("missing link to Settings");
    if (welcome.querySelector(".chat-welcome-step .chip")) {
      checks.push("welcome step still renders grey pill chips");
    }
  }

  const noModelBar = document.getElementById("chat-no-model-bar");
  if (!noModelBar) {
    checks.push("missing #chat-no-model-bar");
  } else if (!noModelBar.querySelector('a[href="#/settings"]')) {
    checks.push("no-model bar missing Settings link");
  }

  if (window.innerWidth <= 420 && document.documentElement.scrollWidth > window.innerWidth + 1) {
    checks.push("welcome view overflows phone viewport: " + document.documentElement.scrollWidth);
  }

  const input = document.getElementById("chat-input");
  const sendBtn = document.getElementById("chat-send-btn");
  if (!input || input.disabled) checks.push("composer input disabled when no model reachable");
  if (!sendBtn || sendBtn.disabled) checks.push("send button disabled when no model reachable");

  // Sending a message is not blocked and dismisses the welcome for good
  if (input && sendBtn) {
    input.value = "Hello Eva";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    sendBtn.click();
    await waitFor(() => !document.getElementById("chat-welcome"), "welcome removed after send");
    if (localStorage.getItem("eva.welcome.dismissed") !== "1") {
      checks.push("welcome dismissal not persisted after first message");
    }
  }

  const out = document.createElement("div");
  out.id = "scenario-result";
  out.hidden = true;
  out.textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
  document.body.append(out);
})();
"##;

    let driver_b = r##"
const checks = [];
function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }
async function waitFor(fn, label, ms = 25000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = fn();
    if (v) return v;
    await sleep(30);
  }
  checks.push("timeout: " + label);
  return null;
}

(async () => {
  await waitFor(() => {
    const v = document.getElementById("signin-view");
    return v && !v.hidden;
  }, "signin view visible");

  const view = document.getElementById("signin-view");
  const cmdText = view.querySelector("#signin-cmd-host")?.textContent || "";
  if (!cmdText.includes("eva setup token --copy")) {
    checks.push("missing eva setup token --copy command box");
  }
  const enter = document.getElementById("signin-submit");
  enter.scrollIntoView({block: "center", behavior: "instant"});
  const rect = enter.getBoundingClientRect();
  const hit = document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2);
  if (!hit || !enter.contains(hit) || rect.left < 0 || rect.right > innerWidth) {
    checks.push("sign-in button is covered or outside the screen");
  }
  if (document.getElementById("rail")?.getClientRects().length || document.getElementById("chat-threads-btn")?.getClientRects().length) {
    checks.push("signed-out navigation takes up space");
  }
  const input = document.getElementById("signin-token");
  const toggle = document.getElementById("signin-token-toggle");
  if (!input || input.type !== "password") checks.push("token input must start as password");
  if (!toggle) {
    checks.push("missing show/hide toggle");
  } else {
    toggle.click();
    if (input.type !== "text" || toggle.textContent.trim() !== "Hide") {
      checks.push("toggle did not reveal token");
    }
    toggle.click();
    if (input.type !== "password" || toggle.textContent.trim() !== "Show") {
      checks.push("toggle did not re-hide token");
    }
  }

  // Wrong token -> 401 plain message
  input.value = "wrong-token";
  document.getElementById("signin-submit").click();
  await waitFor(
    () => (document.getElementById("signin-error")?.textContent || "").includes("not accepted"),
    "wrong token message",
  );
  if (sessionStorage.getItem("eva.session.token")) {
    checks.push("wrong token remained in sessionStorage");
  }
  if (localStorage.getItem("eva.session.token")) {
    checks.push("token leaked to localStorage");
  }

  // Server does not answer -> plain message
  const savedFetch = window.fetch;
  window.fetch = () => Promise.reject(new TypeError("Failed to fetch"));
  input.value = "any-token";
  document.getElementById("signin-submit").click();
  await waitFor(
    () => (document.getElementById("signin-error")?.textContent || "").includes("did not answer"),
    "server did not answer message",
  );
  window.fetch = savedFetch;

  // Phone-width overflow check on sign-in view
  if (window.innerWidth <= 420 && document.documentElement.scrollWidth > window.innerWidth + 1) {
    checks.push("signin view overflows phone viewport: " + document.documentElement.scrollWidth);
  }

  // #signin-remember defaults to checked on loopback (127.0.0.1)
  const remember = document.getElementById("signin-remember");
  if (!remember) {
    checks.push("missing #signin-remember checkbox");
  } else if (!remember.checked) {
    checks.push("#signin-remember should default to checked on loopback");
  }

  // Valid token with remember checked -> persists in localStorage, cleared on sign-out
  input.value = "valid-demo-token";
  document.getElementById("signin-submit").click();
  await waitFor(() => document.getElementById("signin-view").hidden, "signin view hidden after remembered login");
  if (localStorage.getItem("eva.session.token") !== "valid-demo-token") {
    checks.push("remembered token not stored in localStorage");
  }
  if (sessionStorage.getItem("eva.session.token")) {
    checks.push("remembered token should not also remain in sessionStorage");
  }

  // Sign out clears BOTH storages completely
  const signoutBtn = document.getElementById("signout-btn");
  if (signoutBtn) {
    signoutBtn.click();
  }
  await waitFor(() => !document.getElementById("signin-view").hidden, "signin view returned after signout");
  if (localStorage.getItem("eva.session.token") || sessionStorage.getItem("eva.session.token")) {
    checks.push("signout did not clear both storages");
  }

  // Unchecked -> stores only in sessionStorage
  if (remember) remember.checked = false;
  input.value = "valid-demo-token";
  document.getElementById("signin-submit").click();
  await waitFor(() => document.getElementById("signin-view").hidden, "signin view hidden after session-only login");
  if (sessionStorage.getItem("eva.session.token") !== "valid-demo-token") {
    checks.push("session-only token not stored in sessionStorage");
  }
  if (localStorage.getItem("eva.session.token")) {
    checks.push("session-only token leaked to localStorage");
  }
  const out = document.createElement("div");
  out.id = "scenario-result";
  out.hidden = true;
  out.textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
  document.body.append(out);
})();
"##;

    let driver_c = r##"
const checks = [];
function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }
async function waitFor(fn, label, ms = 25000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = fn();
    if (v) return v;
    await sleep(30);
  }
  checks.push("timeout: " + label);
  return null;
}

(async () => {
  await waitFor(() => document.getElementById("chat-welcome"), "ready-lane welcome card");
  await waitFor(() => document.querySelector('#chat-welcome .chat-setup-more[aria-busy="false"]'),
    "ready-lane setup suggestions");
  const welcome = document.getElementById("chat-welcome");
  if (!welcome) {
    checks.push("missing #chat-welcome");
  } else {
    const text = welcome.textContent || "";
    if (!text.includes("A model is ready: Local GPU (Qwen 2.5 Coder 14B)")) {
      checks.push("missing ready lane label in welcome: " + text);
    }
    if (!text.includes("Choose what to use Eva for") || !welcome.querySelector('a[href="#/packs"]')) {
      checks.push("missing Choose what to use Eva for Packs step in welcome");
    }
    if (!text.includes("optional next step") || !text.includes("Optional")) {
      checks.push("expected larger recommended model to be offered as an optional next step: " + text);
    }
    const cs = getComputedStyle(welcome);
    if (window.innerWidth >= 1000 && parseFloat(cs.marginTop) > 8 && parseFloat(cs.marginBottom) < 4) {
      checks.push("welcome card pinned to bottom instead of centered: mt=" + cs.marginTop + " mb=" + cs.marginBottom);
    }
    if (document.getElementById("chat-no-model-bar")) {
      checks.push("no-model bar should not appear when a lane is reachable");
    }
    const closeBtn = welcome.querySelector('button[aria-label="Close welcome"]');
    if (!closeBtn) {
      checks.push("missing close welcome button");
    } else {
      closeBtn.click();
      await waitFor(() => !document.getElementById("chat-welcome"), "welcome closed");
      if (!document.querySelector(".chat-prompts")) {
        checks.push("example questions not shown after closing welcome");
      }
      if (localStorage.getItem("eva.welcome.dismissed") !== "1") {
        checks.push("welcome close not persisted");
      }
    }
  }

  const out = document.createElement("div");
  out.id = "scenario-result";
  out.hidden = true;
  out.textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
  document.body.append(out);
})();
"##;


    let driver_d = r##"
import { browserDeviceName, fetchOverview, pairCodeFromText } from "/ui/api.js";
import { pairLinkIncomplete, pairRefusalMessage } from "/ui/app.js";

const GOOD = "0123456789abcdef0123456789abcdef";
const USED = "ffffffffffffffffffffffffffffffff";
const HAND_SET_TOKEN = "abcdefabcdefabcdefabcdefabcdefab";
const TOKEN_KEY = "eva.session.token";
const checks = [];

// This script runs right after the page's own script started: by now the code has left the address.
if (window.location.search === "?open=1") {
  if (window.location.hash !== "#/machines" || window.location.href.includes("pair=")) {
    checks.push("signed-in boot lost --page or kept pair code: " + window.location.href);
  }
} else if (window.location.hash !== "" || window.location.href.includes("pair=")) {
  checks.push("the code is still in the address at start: " + window.location.href);
}

// Count the claims the page sends from here on.
let claimsSent = 0;
// On desktop, finish the sign-in checks in the same event as opening the second
// link. The browser has changed the address but has not dispatched hashchange.
// On the phone, exercise the normal request order.
const race = window.innerWidth > 420 && !window.location.search;
const opening = new Set([
  "/api/dots/eva/threads", "/api/dots/eva/messages", "/api/approvals",
  "/api/settings/harness", "/api/local/model-connections", "/api/local/lanes",
]);
let releaseLanes;
const holdLanes = new Promise(resolve => { releaseLanes = resolve; });
const pageFetch = window.fetch.bind(window);
window.fetch = async (input, init) => {
  const path = new URL(input?.url || input, location.href).pathname;
  if (path === "/api/pair/claim") claimsSent += 1;
  const response = await pageFetch(input, init);
  if (race && claimsSent === 1 && opening.has(path)) {
    if (!response.ok) opening.delete(path);
    else {
      const read = response.json.bind(response);
      response.json = async () => {
        const body = await read();
        opening.delete(path);
        if (path === "/api/local/lanes") await holdLanes;
        return body;
      };
    }
  }
  return response;
};

function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }
async function waitFor(fn, label, ms = 25000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = fn();
    if (v) return v;
    await sleep(30);
  }
  checks.push("timeout: " + label);
  return null;
}
const byId = (id) => document.getElementById(id);
const errorText = () => (byId("signin-error")?.textContent || "");
const shown = (id) => { const n = byId(id); return Boolean(n && !n.hidden && n.offsetParent !== null); };
function storageHolds(text) {
  for (const store of [sessionStorage, localStorage]) {
    for (let i = 0; i < store.length; i += 1) {
      const key = store.key(i) || "";
      if (key.includes(text) || String(store.getItem(key)).includes(text)) return true;
    }
  }
  return false;
}
function tokenStored() {
  return sessionStorage.getItem(TOKEN_KEY) || localStorage.getItem(TOKEN_KEY) || "";
}
async function signOut() {
  byId("signout-btn").click();
  await waitFor(() => !byId("signin-view").hidden, "sign-in page back after sign-out");
  if (tokenStored()) checks.push("sign-out left a token behind");
}

(async () => {
  // Fresh boot while already signed in: `#pair=<code&go=#/machines>` strips the code, sends no
  // claim, skips sign-in and opens `#/machines`.
  if (window.location.search === "?open=1") {
    await waitFor(
      () => byId("signin-view").hidden && !byId("main-content").hidden && document.querySelector("#main-content h1")?.textContent === "Computers",
      "signed-in machines page after boot",
    );
    await sleep(200);
    if (claimsSent !== 0) checks.push("already-signed-in boot claimed a code: " + claimsSent);
    if (window.location.hash !== "#/machines") checks.push("hash did not stay #/machines: " + window.location.hash);
    if (window.location.href.includes("pair=")) checks.push("pair code returned to address: " + window.location.href);
    if (!checks.length) {
      // The same browser later, with a sign-in that Eva no longer takes.
      sessionStorage.setItem(TOKEN_KEY, "old-demo-token");
      window.location.href = "/?open=2#pair=" + GOOD;
      return;
    }
    const out = document.createElement("div");
    out.id = "scenario-result";
    out.hidden = true;
    out.textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
    document.body.append(out);
    return;
  }

  // An old sign-in is asked about once, and then the code of the link signs in.
  if (window.location.search === "?open=2") {
    await waitFor(() => !byId("signin-view").hidden && !byId("signin-pair-connect").hidden, "the link offered after an old sign-in");
    byId("signin-pair-connect").click();
    await waitFor(() => byId("signin-view").hidden, "signed in with the link after an old sign-in");
    if (claimsSent !== 1) checks.push("the code was sent " + claimsSent + " times");
    const out = document.createElement("div");
    out.id = "scenario-result";
    out.hidden = true;
    out.textContent = checks.length ? "FAIL: " + checks.join("; ") : "PASS";
    document.body.append(out);
    return;
  }

  // Page words: loopback hosts point to eva open; other devices keep eva connect (no literal backticks).
  for (const host of ["127.0.0.1", "localhost", "[::1]"]) {
    for (const status of [410, 403, 429, 500]) {
      const msg = pairRefusalMessage({ status }, host);
      if (!msg.includes("eva open") || msg.includes("eva connect") || msg.includes("`")) {
        checks.push("loopback refusal for " + status + " on " + host + ": " + msg);
      }
    }
    const cut = pairLinkIncomplete(host);
    if (!cut.includes("eva open") || cut.includes("eva connect") || cut.includes("`")) {
      checks.push("loopback incomplete link on " + host + ": " + cut);
    }
  }
  for (const host of ["eva.example.com", "192.0.2.10"]) {
    for (const status of [410, 403, 429, 500]) {
      const msg = pairRefusalMessage({ status }, host);
      if (!msg.includes("eva connect") || msg.includes("eva open") || msg.includes("`")) {
        checks.push("remote refusal for " + status + " on " + host + ": " + msg);
      }
    }
    const cut = pairLinkIncomplete(host);
    if (!cut.includes("eva connect") || cut.includes("eva open") || cut.includes("`")) {
      checks.push("remote incomplete link on " + host + ": " + cut);
    }
  }

  // Reading a code out of what a person pastes.
  if (pairCodeFromText("http://192.0.2.10:4310/app/#pair=" + GOOD.toUpperCase()) !== GOOD) {
    checks.push("a pasted link must give its code");
  }
  if (pairCodeFromText("  " + GOOD + "\n") !== GOOD) checks.push("a bare code must be read");
  for (const notACode of ["", "valid-demo-token", GOOD.slice(1), GOOD + "0", "#pair=" + GOOD + "&x=1", GOOD.slice(0, 31) + "g", "a".repeat(64)]) {
    if (pairCodeFromText(notACode) !== "") checks.push("not a code, but read as one: " + notACode);
  }
  for (const [agent, want] of [
    ["Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0", "Firefox on Linux"],
    ["Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36", "Chrome on Windows"],
    ["Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0", "Edge on Windows"],
    ["Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15", "Safari on macOS"],
    ["Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1", "Safari on iPhone"],
    ["something else entirely", "Browser"],
  ]) {
    const got = browserDeviceName(agent);
    if (got !== want) checks.push("browser name for " + want + " was " + got);
  }
  if (browserDeviceName().length > 64 || !browserDeviceName()) checks.push("this browser's name is empty or too long");

  // 1. The link was opened: the sign-in page shows one button, and nothing was sent yet.
  await waitFor(() => !byId("signin-view").hidden && shown("signin-pair-card"), "connect card shown");
  if (!shown("signin-pair-connect")) checks.push("missing Connect this browser button");
  if ((byId("signin-pair-connect")?.textContent || "").trim() !== "Connect this browser") {
    checks.push("connect button label wrong");
  }
  const cardText = byId("signin-pair-card")?.textContent || "";
  if (!cardText.includes("eva open") || cardText.includes("eva connect")) {
    checks.push("loopback connect card wording wrong: " + cardText);
  }
  const connectHint = byId("signin-connect-hint")?.textContent || "";
  if (!connectHint.includes("eva connect")) {
    checks.push("other-device hint lost eva connect: " + connectHint);
  }
  if (shown("signin-token-field") || shown("signin-submit")) checks.push("the token form must be hidden while a link is open");
  if (!shown("signin-remember")) checks.push("Stay signed in must be offered with the connect button");
  if (!byId("signin-remember").checked) checks.push("#signin-remember should default to checked on loopback");
  if (window.location.hash !== "") checks.push("the code is still in the address: " + window.location.href);
  await sleep(400);
  if (claimsSent !== 0) checks.push("the code was claimed without a click");
  if (storageHolds(GOOD)) checks.push("the code was written to storage");
  if (tokenStored()) checks.push("a token was stored before connecting");
  if (window.innerWidth <= 420 && document.documentElement.scrollWidth > window.innerWidth + 1) {
    checks.push("connect card overflows phone viewport: " + document.documentElement.scrollWidth);
  }

  // 2. One click connects: the token is stored the way the checkbox says, the code nowhere.
  byId("signin-pair-connect").click();
  await waitFor(() => byId("signin-view").hidden, "signed in after Connect this browser");
  if (localStorage.getItem(TOKEN_KEY) !== "valid-demo-token") checks.push("connect did not store the token in localStorage");
  if (sessionStorage.getItem(TOKEN_KEY)) checks.push("remembered token should not also be in sessionStorage");
  if (claimsSent !== 1) checks.push("expected one claim after the click, saw " + claimsSent);
  if (storageHolds(GOOD)) checks.push("the code was written to storage after connecting");
  if (window.location.href.includes("pair=")) checks.push("the code came back into the address");

  // 2b. While already signed in, a fresh link carrying --page strips the code, sends no claim
  //     and opens that page without showing sign-in.
  if (race) await waitFor(() => opening.size === 0, "initial chat checks");
  window.location.hash = "#pair=" + GOOD + "&go=" + encodeURIComponent("#/machines");
  releaseLanes();
  await waitFor(
    () => window.location.hash === "#/machines" && document.querySelector("#main-content h1")?.textContent === "Computers",
    "target page opened while signed in",
  );
  await sleep(150);
  if (!byId("signin-view").hidden) checks.push("already-signed-in browser was sent to sign-in");
  if (window.location.href.includes("pair=")) checks.push("code stayed in address while signed in");
  if (claimsSent !== 1) checks.push("already-signed-in browser claimed a code: " + claimsSent);
  if (localStorage.getItem(TOKEN_KEY) !== "valid-demo-token") checks.push("already-signed-in token was disturbed");

  // 3. A used link pasted into this open tab only changes the part after #: the card shows
  //    again, and on loopback the refusal points to `eva open`.
  await signOut();
  if (shown("signin-pair-card") || !shown("signin-token-field")) checks.push("after sign-out the token form must show");
  window.location.hash = "#pair=" + USED;
  await waitFor(() => shown("signin-pair-card"), "connect card after a pasted link");
  if (window.location.hash !== "") checks.push("a pasted link's code stayed in the address");
  await sleep(200);
  if (claimsSent !== 1) checks.push("a pasted link was claimed without a click");
  byId("signin-pair-connect").click();
  await waitFor(
    () => errorText().includes("This link was used or has run out. Run eva open for a new one."),
    "plain sentence for a used link on loopback",
  );
  if (errorText().includes("eva connect")) checks.push("loopback used link still mentions eva connect");
  if (shown("signin-pair-card") || !shown("signin-token-field")) checks.push("after a refused link the token form must show");
  if (tokenStored()) checks.push("a refused link stored a token");
  if (storageHolds(USED)) checks.push("a refused code was written to storage");

  // 4. A link that was cut short says so (pointing to `eva open` on loopback), and still leaves the address.
  window.location.hash = "#pair=abc";
  await waitFor(
    () => errorText().includes("This link is not complete. Run eva open for a new one."),
    "plain sentence for a cut link on loopback",
  );
  if (window.location.hash !== "") checks.push("a cut link stayed in the address");

  // 5. "Use an access token instead" drops the link without sending anything, while keeping `--page`.
  window.location.hash = "#pair=" + GOOD + "&go=" + encodeURIComponent("#/machines");
  await waitFor(() => shown("signin-pair-card"), "connect card before cancel");
  if (window.location.hash !== "#/machines") checks.push("signed-out link lost --page: " + window.location.hash);
  const before = claimsSent;
  byId("signin-pair-cancel").click();
  await waitFor(() => shown("signin-token-field") && !shown("signin-pair-card"), "token form after cancel");
  byId("signin-form").requestSubmit();
  await waitFor(() => errorText().includes("Enter your access token or one-time code"), "empty box message");
  if (claimsSent !== before) checks.push("a dropped link was still claimed");

  // 6. The same link pasted into the sign-in box works, here without Stay signed in.
  byId("signin-remember").checked = false;
  byId("signin-token").value = "http://192.0.2.10:4310/app/#pair=" + GOOD;
  byId("signin-submit").click();
  await waitFor(() => byId("signin-view").hidden, "signed in with a pasted link");
  if (sessionStorage.getItem(TOKEN_KEY) !== "valid-demo-token") checks.push("pasted link did not store the token in sessionStorage");
  if (localStorage.getItem(TOKEN_KEY)) checks.push("session-only token leaked to localStorage");
  if (storageHolds(GOOD)) checks.push("the pasted code was written to storage");

  // 7. A bare code that no longer works gets the same plain sentence.
  await signOut();
  byId("signin-token").value = USED;
  byId("signin-submit").click();
  await waitFor(() => errorText().includes("This link was used or has run out."), "plain sentence for a used bare code");
  if (tokenStored()) checks.push("a refused bare code stored a token");
  // A late "not signed in" answer to some other request leaves that sentence alone.
  await fetchOverview().catch(() => {});
  if (!errorText().includes("This link was used or has run out.")) checks.push("a late 401 replaced the refusal sentence");

  // 8. A token someone set by hand can look like a code: refused as a code, it still signs in.
  byId("signin-remember").checked = false;
  byId("signin-token").value = HAND_SET_TOKEN;
  byId("signin-submit").click();
  await waitFor(() => byId("signin-view").hidden, "signed in with a hand-set token that looks like a code");
  if (sessionStorage.getItem(TOKEN_KEY) !== HAND_SET_TOKEN) checks.push("hand-set token not stored");

  if (checks.length) {
    const out = document.createElement("div");
    out.id = "scenario-result";
    out.hidden = true;
    out.textContent = "FAIL: " + checks.join("; ");
    document.body.append(out);
    return;
  }
  // 9. Now reload into a fresh boot while signed in, with `#pair=GOOD&go=#/machines`.
  window.location.href = "/?open=1#pair=" + GOOD + "&go=" + encodeURIComponent("#/machines");
  await new Promise(() => {});
})();
"##;

    let server_thread = thread::spawn(move || {
        while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                continue;
            }
            let parts: Vec<&str> = req_line.split_whitespace().collect();
            let method = parts.first().copied().unwrap_or("GET");
            let target = parts.get(1).copied().unwrap_or("/");
            let mut auth_header = String::new();
            let mut content_len: usize = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                    break;
                }
                let lower = line.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("authorization:") {
                    auth_header = v.trim().to_string();
                } else if let Some(v) = lower.strip_prefix("content-length:") {
                    content_len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut req_body = vec![0u8; content_len];
            if content_len > 0 {
                let _ = reader.read_exact(&mut req_body);
            }

            let cur_mode = mode_bg.lock().unwrap().clone();
            let trial = matches!(cur_mode.as_str(), "trial" | "trial-url");
            let auth_on = trial || cur_mode == "auth" || cur_mode == "pair";
            let signed_in = auth_header == "bearer valid-demo-token"
                || (cur_mode == "trial" && auth_header == format!("bearer {}", "c".repeat(64)))
                || (cur_mode == "pair" && auth_header == format!("bearer {HAND_SET_TOKEN}"));
            let (status, ct, body): (&str, &str, Vec<u8>) = match target {
                "/" | "/index.html" | "/?trial=1" | "/?open=1" | "/?open=2" => {
                    let html = std::str::from_utf8(eva_web::asset("index.html").unwrap().bytes)
                        .unwrap();
                    let script = if trial {
                        "/driver-trial.js"
                    } else if cur_mode == "auth" {
                        "/driver-b.js"
                    } else if cur_mode == "pair" {
                        "/driver-d.js"
                    } else if cur_mode == "fresh-ready" {
                        "/driver-c.js"
                    } else {
                        "/driver-a.js"
                    };
                    let injected = html.replacen(
                        "  </body>",
                        &format!("    <script type=\"module\" src=\"{script}\"></script>\n  </body>"),
                        1,
                    );
                    ("200 OK", "text/html; charset=utf-8", injected.into_bytes())
                }
                "/driver-a.js" => (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    driver_a.as_bytes().to_vec(),
                ),
                "/driver-b.js" => (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    driver_b.as_bytes().to_vec(),
                ),
                "/driver-c.js" => (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    driver_c.as_bytes().to_vec(),
                ),
                "/driver-d.js" => (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    driver_d.as_bytes().to_vec(),
                ),
                "/driver-trial.js" => (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    include_bytes!("fixtures/trial-signin.js").to_vec(),
                ),
                "/api/health" => {
                    let trial_health;
                    let body = if cur_mode == "trial" {
                        trial_health = serde_json::json!({
                            "status":"ok", "version":"0.9.6", "bearer_auth_enforced":true,
                            "trial":true, "trial_file_id":"4".repeat(32), "bind":addr.to_string(),
                            "features":["work_level"]
                        }).to_string();
                        &trial_health
                    } else if auth_on {
                        r#"{"status":"ok","version":"0.9.6","bearer_auth_enforced":true}"#
                    } else {
                        r#"{"status":"ok","version":"0.9.6","bearer_auth_enforced":false}"#
                    };
                    ("200 OK", "application/json", body.as_bytes().to_vec())
                }
                // The token-free claim, as the daemon answers it: the token for the waiting
                // code, 410 for a code that was used or ran out.
                "/api/pair/claim" if method == "POST" => {
                    let sent: Value = serde_json::from_slice(&req_body).unwrap_or(Value::Null);
                    let good = sent["code"] == GOOD_PAIR_CODE;
                    claims_bg.lock().unwrap().push((auth_header.clone(), sent));
                    if good {
                        (
                            "200 OK",
                            "application/json",
                            br#"{"token":"valid-demo-token","server_name":"studio","version":"0.9.6"}"#.to_vec(),
                        )
                    } else {
                        (
                            "410 Gone",
                            "application/json",
                            br#"{"error":"No code is waiting: it was used, cancelled or never made. Run `eva phone` on the computer for a new one."}"#.to_vec(),
                        )
                    }
                }
                _ if auth_on && target.starts_with("/api/") && !signed_in => {
                    (
                        "401 Unauthorized",
                        "application/json",
                        br#"{"error":"unauthorized"}"#.to_vec(),
                    )
                }
                "/api/local/work-level" if cur_mode == "trial" => (
                    "200 OK",
                    "application/json",
                    br#"{"level":"turbo"}"#.to_vec(),
                ),
                "/api/overview" => (
                    "200 OK",
                    "application/json",
                    br#"{"dots":[{"id":"eva","name":"Eva","enabled":true}],"runs":{"available":true,"waiting":0,"running":0,"active":[],"recent":[]}}"#.to_vec(),
                ),
                "/api/dots/eva/threads" if method == "POST" => (
                    "200 OK",
                    "application/json",
                    br#"{"thread":{"id":"th-1","dot_id":"eva","title":"Hello Eva","created_at":"2026-12-04T00:00:00Z","updated_at":"2026-12-04T00:00:00Z"}}"#.to_vec(),
                ),
                // The page asks with `?limit=`.
                t if t.starts_with("/api/dots/eva/threads") => (
                    "200 OK",
                    "application/json",
                    br#"{"threads":[]}"#.to_vec(),
                ),
                t if t.starts_with("/api/dots/eva/messages") => (
                    "200 OK",
                    "application/json",
                    br#"{"messages":[]}"#.to_vec(),
                ),
                "/api/dots/eva/chat/stream" if method == "POST" => {
                    chat_posts_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    (
                        "200 OK",
                        "application/json",
                        br#"{"reply":{"id":1,"sender":"assistant","content":"No model is reachable right now."}}"#.to_vec(),
                    )
                }
                t if t.starts_with("/api/approvals") => (
                    "200 OK",
                    "application/json",
                    br#"{"approvals":[]}"#.to_vec(),
                ),
                "/api/local/lanes" => {
                    let body = if cur_mode == "fresh-ready" {
                        br#"{"checked_at":"2026-12-04T00:00:00Z","lanes":[{"id":"local-gpu","label":"Local GPU (Qwen 2.5 Coder 14B)","kind":"OpenAI-compatible server","host":"127.0.0.1","enabled":true,"reachable":true,"needs_reauth":false,"detail":""}]}"#.to_vec()
                    } else {
                        br#"{"checked_at":"2026-12-04T00:00:00Z","lanes":[{"id":"local-gpu","label":"Local GPU","kind":"OpenAI-compatible server","enabled":true,"reachable":false,"needs_reauth":false,"detail":"Server not running."}]}"#.to_vec()
                    };
                    ("200 OK", "application/json", body)
                }
                "/api/local/recommendation" => (
                    "200 OK",
                    "application/json",
                    br#"{"checked_at":"2026-12-04T00:00:00Z","hardware":{"backend":"vulkan"},"recommendation":{"pick":{"id":"qwen2.5-coder-14b-q4","model":"qwen2.5-coder:14b","label":"Qwen 2.5 Coder 14B (Q4)"}}}"#.to_vec(),
                ),
                "/api/local/machines" => (
                    "200 OK",
                    "application/json",
                    br#"{"checked_at":"2026-12-04T00:00:00Z","add_command":"eva machines add <name> <user@host>","machines":[]}"#.to_vec(),
                ),
                other => match eva_web::asset(other) {
                    Some(a) => ("200 OK", a.content_type, a.bytes.to_vec()),
                    None => ("404 Not Found", "text/plain; charset=utf-8", b"Not found".to_vec()),
                },
            };

            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                eva_web::CSP
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });

    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("first-run/signin mock server ready");

    let mut session = launch_cdp_session(browser_bin);
    for (scen, viewport) in [
        ("fresh-no-model", "1280,800"),
        ("fresh-no-model", "390,844"),
        ("fresh-ready", "1280,800"),
        ("auth", "1280,800"),
        ("auth", "390,844"),
        ("auth", "320,640"),
        ("pair", "1280,800"),
        ("pair", "390,844"),
        ("trial", "320,740"),
        ("trial-url", "390,844"),
    ] {
        let (w, h) = parse_viewport(viewport);
        *mode.lock().unwrap() = scen.to_string();
        // Opened the way a link from `eva connect` or `eva try` does.
        let url = if scen == "pair" || scen == "trial" {
            format!("http://{addr}/#pair={GOOD_PAIR_CODE}")
        } else if scen == "trial-url" {
            format!("http://{addr}/?trial=1")
        } else {
            format!("http://{addr}/#/")
        };
        let result_val = session
            .open_and_wait(
                &url,
                w,
                h,
                false,
                r#"document.getElementById("scenario-result")?.textContent || """#,
                &format!("scenario-result ({scen})"),
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap_or_else(|err| panic!("scenario {scen} ({viewport}) failed: {err}"));
        let result = result_val.as_str().unwrap_or("");
        assert_eq!(result, "PASS", "scenario {scen} ({viewport}) failed: {result}");
    }
    drop(session);
    assert!(
        chat_posts.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "expected chat send to be allowed when no model is reachable"
    );
    // What the "pair" scenario sent to the claim route, twice over (two window sizes): the
    // opened link, the used link, the pasted link, the used bare code, the hand-set token, and the
    // link that signs in after an old sign-in.
    let claims = claims.lock().unwrap();
    let codes: Vec<&str> = claims
        .iter()
        .map(|(_, sent)| sent["code"].as_str().unwrap_or(""))
        .collect();
    let one_run = [
        GOOD_PAIR_CODE,
        USED_PAIR_CODE,
        GOOD_PAIR_CODE,
        USED_PAIR_CODE,
        HAND_SET_TOKEN,
        GOOD_PAIR_CODE,
    ];
    // Each trial opens a used link and a good one.
    let one_trial = [USED_PAIR_CODE, GOOD_PAIR_CODE];
    assert_eq!(
        codes,
        [&one_run[..], &one_run, &one_trial, &one_trial].concat(),
        "claims sent by the page"
    );
    for (auth, sent) in claims.iter() {
        assert!(
            auth.is_empty(),
            "a claim must not carry a token, got Authorization: {auth}"
        );
        let device = sent["device_name"].as_str().unwrap_or("");
        assert!(
            !device.is_empty() && device.chars().count() <= 64 && device.contains(" on "),
            "the claim names this browser plainly, got {device:?}"
        );
    }
    drop(claims);

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();
}

#[test]
fn preview_serves_packs_approvals_and_plugin_tools() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // GET /api/local/packs
    let (status, _, body) = http_get(addr, "/api/local/packs");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let packs_json: Value = serde_json::from_str(&body).expect("valid packs JSON");
    let packs = packs_json["packs"].as_array().expect("packs array");
    assert!(packs.len() >= 4, "expected at least 4 sample packs");
    assert!(packs.iter().any(|p| p["id"] == "coding-helper" && p["status"]["state"] == "not_set_up"));
    assert!(packs.iter().any(|p| p["id"] == "writing-research" && p["status"]["state"] == "partly_set_up"));
    assert!(packs.iter().any(|p| p["id"] == "cloud-assistant" && p["status"]["state"] == "ready" && p["download_bytes"] == 0));

    // GET /api/local/packs/{id}/plan (+ without_local_model=1 & 404)
    let (status, _, body) = http_get(addr, "/api/local/packs/coding-helper/plan");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let plan: Value = serde_json::from_str(&body).expect("valid pack plan JSON");
    assert_eq!(plan["pack_id"], "coding-helper");
    assert_eq!(plan["local_model"]["status"], "selected");
    assert!(!plan["steps"].as_array().unwrap().is_empty());

    let (status, _, body) = http_get(addr, "/api/local/packs/heavy-vision/plan");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let no_fit_plan: Value = serde_json::from_str(&body).expect("valid no_fit plan JSON");
    assert_eq!(no_fit_plan["local_model"]["status"], "no_fit");
    assert_eq!(no_fit_plan["can_apply"], false);

    let (status, _, body) = http_get(addr, "/api/local/packs/heavy-vision/plan?without_local_model=1");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let skipped_plan: Value = serde_json::from_str(&body).expect("valid skipped plan JSON");
    assert_eq!(skipped_plan["local_model"]["status"], "skipped_by_choice");
    assert_eq!(skipped_plan["can_apply"], true);

    let (status, _, _) = http_get(addr, "/api/local/packs/unknown-pack/plan");
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    // POST setup: 400 refusal, 202 start, 409 conflict, GET job, POST stop
    let (status, _, _) = http_post(addr, "/api/local/packs/heavy-vision/setup", r#"{"without_local_model":false}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");

    let (status, _, body) = http_post(addr, "/api/local/packs/coding-helper/setup", r#"{"without_local_model":false}"#);
    assert_eq!(status, "HTTP/1.1 202 Accepted");
    let job: Value = serde_json::from_str(&body).expect("valid job JSON");
    let job_id = job["job_id"].as_str().expect("job_id").to_string();
    assert_eq!(job["state"], "running");

    let (status, _, _) = http_post(addr, "/api/local/packs/writing-research/setup", r#"{"without_local_model":false}"#);
    assert_eq!(status, "HTTP/1.1 409 Conflict");

    let (status, _, body) = http_get(addr, &format!("/api/local/packs/jobs/{job_id}"));
    assert_eq!(status, "HTTP/1.1 200 OK");
    let polled: Value = serde_json::from_str(&body).expect("valid polled job JSON");
    assert!(polled["overall_done_bytes"].as_u64().unwrap_or(0) > 0);
    assert!(polled["overall_total_bytes"].as_u64().unwrap_or(0) > 0);

    let (status, _, body) = http_post(addr, &format!("/api/local/packs/jobs/{job_id}/stop"), "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let stopped_job: Value = serde_json::from_str(&body).expect("valid stopped job JSON");
    assert_eq!(stopped_job["state"], "stopped");

    // DELETE /api/local/packs/{id}
    let (status, _, body) = http_request(addr, "DELETE", "/api/local/packs/cloud-assistant", None);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let removed: Value = serde_json::from_str(&body).expect("valid remove JSON");
    assert_eq!(removed["pack_id"], "cloud-assistant");
    assert!(!removed["removed_files"].as_array().unwrap().is_empty());
    assert!(!removed["kept_shared_files"].as_array().unwrap().is_empty());

    // GET /api/approvals/{id}
    let (status, _, body) = http_get(addr, "/api/approvals/apr-expired-01");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let apr: Value = serde_json::from_str(&body).expect("valid approval detail JSON");
    assert_eq!(apr["approval"]["status"], "expired");
    assert_eq!(apr["approval"]["kind"], "harness_tool");

    // One example app: its three rows, one change for each request, and an account that keeps its own.
    let rules = |url: &str| -> Vec<String> {
        let (status, _, body) = http_get(addr, url);
        assert_eq!(status, "HTTP/1.1 200 OK");
        let report: Value = serde_json::from_str(&body).unwrap();
        report["groups"].as_array().unwrap().iter()
            .flat_map(|group| group["tools"].as_array().unwrap())
            .map(|tool| format!("{} {}", tool["name"].as_str().unwrap(), tool["rule"].as_str().unwrap()))
            .collect()
    };
    let first = ["list_issues allow", "read_pr allow", "create_issue ask", "add_comment ask", "delete_branch ask"];
    assert_eq!(rules("/api/local/plugins/github/tools"), first);
    let (status, _, body) = http_post(
        addr,
        "/api/local/plugins/github/access",
        r#"{"groups":{"changes":"off"},"tools":{"create_issue":"allow"}}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let saved: Value = serde_json::from_str(&body).expect("valid report");
    assert_eq!((&saved["groups"][1]["rule"], &saved["groups"][1]["different"]), (&serde_json::json!("off"), &serde_json::json!(1)));

    let (status, _, body) = http_get(addr, "/api/local/plugins/linear/tools");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let linear: Value = serde_json::from_str(&body).expect("valid report");
    assert_eq!(linear["listed"], "", "an example that was never asked");
    assert_eq!(http_get(addr, "/api/local/plugins/no-such-app/tools").0, "HTTP/1.1 404 Not Found");

    // A second example cannot inherit or overwrite the choices of the first.
    let (status, _, body) = http_post(
        addr,
        "/api/local/plugins/accounts",
        r#"{"service":"github","label":"Second example"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let created: Value = serde_json::from_str(&body).unwrap();
    let second = format!("/api/local/plugins/{}", created["account"]["id"].as_str().unwrap());
    assert_eq!(rules(&format!("{second}/tools")), first);
    let (status, _, body) = http_post(addr, &format!("{second}/access"), r#"{"tools":{"sample-private-value":"allow"}}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    assert!(!body.contains("sample-private-value"));
    assert_eq!(rules("/api/local/plugins/a1b2c3d4e5f60001/tools")[2..4], ["create_issue allow", "add_comment off"]);

    handle.stop();
}

fn run_headless_driver(
    browser_bin: &str,
    initial_hash: &str,
    driver_name: &str,
    driver_js: &str,
    result_id: &str,
    viewports: &[(&str, bool)],
    virtual_time_budget_ms: u32,
) {
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        initial_hash,
        driver_name,
        driver_js,
        result_id,
        viewports,
        virtual_time_budget_ms,
    );
}

fn run_headless_driver_for_scenario(
    browser_bin: &str,
    scenario: PreviewScenario,
    initial_hash: &str,
    driver_name: &str,
    driver_js: &str,
    result_id: &str,
    viewports: &[(&str, bool)],
    _legacy_budget_ms: u32,
) {
    let wait_helper = r##"
const issues = [];
function waitForState(fn, label, maxMs = 30000) {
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
    const timer = setTimeout(() => {
      issues.push("timeout: " + label);
      done(null);
    }, maxMs);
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
        let handle = preview_with_driver(scenario, driver_name, full_driver.clone());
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

#[test]
fn packs_cards_plan_setup_stop_and_remove_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    await waitForState(
      () =>
        document.querySelector("#main-content h1")?.textContent.trim() === "What do you want to use Eva for?" &&
        document.querySelector(".pack-card"),
      "Packs heading and cards",
    );
    const packsText = document.getElementById("main-content")?.textContent || "";
    if (!packsText.includes("7.0 GB download")) issues.push("missing '7.0 GB download'");
    if (!packsText.includes("Nothing to download")) issues.push("missing 'Nothing to download'");
    if (!packsText.includes("Partly set up")) issues.push("missing 'Partly set up'");
    if (!packsText.includes("Local model file is still missing.")) issues.push("missing partly_set_up missing phrase");
    if (!packsText.includes("Ready")) issues.push("missing 'Ready'");

    // Open heavy-vision plan and toggle without_local_model
    const visionBtn = document.querySelector('.pack-card[data-pack-id="heavy-vision"] .pack-card-foot button');
    visionBtn?.click();
    const noLocalCb = await waitForState(
      () => document.getElementById("pack-no-local-heavy-vision"),
      "no_fit without-local checkbox",
    );
    noLocalCb?.click();
    await waitForState(
      () => document.querySelector('.pack-card[data-pack-id="heavy-vision"]')?.textContent.includes("Setting up without a local model"),
      "skipped_by_choice plan",
    );

    // Open coding-helper plan, start setup, leave to #/models, return to #/packs, verify active job restored, then Stop
    const codingBtn = document.querySelector('.pack-card[data-pack-id="coding-helper"] .pack-card-foot button');
    codingBtn?.click();
    const setupBtn = await waitForState(
      () => Array.from(document.querySelectorAll('.pack-card[data-pack-id="coding-helper"] .pack-plan-actions button')).find((b) => b.textContent.trim() === "Set up"),
      "Set up button",
    );
    setupBtn?.click();
    await waitForState(() => document.getElementById("pack-active-job"), "active pack job panel");
    const jobBar = document.querySelector("#pack-active-job progress.pack-progress-bar");
    if (!jobBar || !jobBar.hasAttribute("max")) issues.push("missing determinate progress bar");
    if (!sessionStorage.getItem("eva.packs.activeJob")) issues.push("active job id not saved in sessionStorage");

    // Leave Packs and come back
    window.location.hash = "#/models";
    await waitForState(() => document.querySelector("#main-content h1")?.textContent.trim() === "Models", "navigated to Models");
    window.location.hash = "#/packs";
    await waitForState(() => document.getElementById("pack-active-job"), "active job restored after returning to Packs");
    const stopBtn = await waitForState(
      () => {
        const b = document.getElementById("pack-job-stop-btn");
        return b && !b.disabled ? b : null;
      },
      "enabled Stop button",
    );
    stopBtn?.click();
    await waitForState(
      () => document.getElementById("pack-active-job")?.textContent.includes("Stopped"),
      "job stopped state",
    );

    // Remove cloud-assistant: asks first, then shows removed and kept shared files
    const cloudBtn = document.querySelector('.pack-card[data-pack-id="cloud-assistant"] .pack-card-foot button');
    cloudBtn?.click();
    const removeBtn = await waitForState(
      () =>
        Array.from(
          document.querySelectorAll('.pack-card[data-pack-id="cloud-assistant"] .pack-plan-actions button'),
        ).find((b) => b.textContent.trim() === "Remove" && !b.disabled),
      "enabled Remove button",
    );
    removeBtn?.click();
    const confirmRemoveBtn = await waitForState(
      () =>
        Array.from(
          document.querySelectorAll('.pack-card[data-pack-id="cloud-assistant"] .pack-remove-confirm button'),
        ).find((b) => b.textContent.trim() === "Confirm remove" && !b.disabled),
      "enabled Confirm remove button",
    );
    confirmRemoveBtn?.click();
    const removeResult = await waitForState(
      () => document.querySelector('.pack-card[data-pack-id="cloud-assistant"] .pack-remove-result'),
      "remove result summary",
    );
    if (removeResult) {
      const rText = removeResult.textContent || "";
      if (!rText.includes("Removed:") || !rText.includes("Kept because another pack still uses them:")) {
        issues.push("remove result missing removed/kept sections");
      }
    }

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/packs",
        "/packs-e2e-driver.js",
        driver_js,
        "packs-e2e-result",
        &[("1280,800", false), ("390,844", true)],
        12000,
    );
}

#[test]
fn a_slow_plugin_list_never_replaces_a_newer_one_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver_js = r##"
    await waitForState(() => document.querySelector("h1")?.textContent === "Computers", "Computers");
    const id = "a1b2c3d4e5f60001";
    const originalFetch = window.fetch;
    const originalTimer = window.setTimeout;
    let deadline, late, catalogues = 0, asked = 0;
    window.setTimeout = (fn, delay, ...args) => {
      if (delay === 60000) deadline = fn;
      return originalTimer(fn, delay, ...args);
    };
    // This transport ignores abort. Expire the real deadline without waiting a minute.
    window.fetch = async (url, opts) => {
      const path = new URL(url, location.href).pathname;
      if (path.startsWith("/api/local/plugins/")) asked++;
      if (path !== "/api/local/plugins" || ++catalogues > 1) return originalFetch(url, opts);
      return new Promise((resolve) => {
        const expire = deadline;
        late = (reply) => resolve(Response.json(reply));
        originalTimer(() => {
          expire();
          if (!opts.signal?.aborted) issues.push("request did not abort at the deadline");
        }, 0);
      });
    };
    location.hash = "#/plugins";
    const again = await waitForState(() => [...document.querySelectorAll("button")]
      .find(b => b.textContent === "Try again" && document.body.innerText.includes("plugin list took too long")),
      "catalogue timeout");
    again.click();
    const row = () => document.querySelector('[data-your-plugin="' + id + '"]');
    const fresh = await waitForState(row, "fresh catalogue");
    late({ plugins: [] });
    await new Promise(resolve => originalTimer(resolve, 0));
    if (!fresh.isConnected) issues.push("late response replaced the catalogue");
    if (asked) issues.push("the list of plugins asked an app");
    // A slow First steps catalogue must not replace the newer Plugins view.
    let finishSetup;
    window.fetch = async (url, opts) => {
      const path = new URL(url, location.href).pathname;
      if (/^\/api\/local\/(hardware|doctor|servers|lanes|packs)$/.test(path)) return Response.json({});
      if (path !== "/api/local/plugins") return originalFetch(url, opts);
      if (!finishSetup) return new Promise(resolve => { finishSetup = resolve; });
      const current = await (await originalFetch(url, opts)).json();
      current.plugins.find(p => p.id === "github").accounts[0].label = "Current catalogue";
      return Response.json(current);
    };
    location.hash = "#/first-steps";
    await waitForState(() => finishSetup, "delayed setup catalogue");
    location.hash = "#/plugins";
    const current = () => row()?.textContent.includes("Current catalogue");
    await waitForState(current, "current catalogue");
    const older = Response.json({});
    older.json = async () => ({ plugins: [] });
    finishSetup(older);
    await new Promise(resolve => originalTimer(resolve, 0));
    const search = document.getElementById("plugins-search-input");
    search.value = "Current";
    search.dispatchEvent(new Event("input", { bubbles: true }));
    if (!current()) issues.push("late First steps result replaced the current catalogue");
    window.fetch = originalFetch;
    window.setTimeout = originalTimer;
"##;
    run_headless_driver(
        browser_bin,
        "#/machines",
        "/plugin-readiness-driver.js",
        driver_js,
        "plugin-readiness-result",
        &[("1280,800", false), ("390,844", true)],
        9000,
    );
}

#[test]
fn the_rows_of_an_app_save_and_show_errors_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver_js = r##"
    const page = (id) => document.querySelector('[data-app-page="' + id + '"]');
    const rule = (row, word) => document.querySelector('[data-rule-of="' + row + '"] [data-rule="' + word + '"]');
    const on = (row, word) => rule(row, word)?.getAttribute("aria-pressed") === "true";
    const gh = "a1b2c3d4e5f60001", linear = "a1b2c3d4e5f60002";
    (await waitForState(() => document.querySelector('[data-your-plugin="' + gh + '"] a'), "the GitHub example")).click();
    await waitForState(() => on("reads", "allow") && on("changes", "ask") && on("danger", "ask"), "three rows");
    document.querySelector('[data-rule-of="changes"] .app-rule-open').click();
    rule("tool:create_issue", "off").click();
    await waitForState(() => on("tool:create_issue", "off"), "one tool off");
    if (!on("tool:add_comment", "ask") || !on("changes", "ask")) issues.push("one tool changed its row");

    // A choice that Eva did not save is not shown as saved.
    const fetchAccess = window.fetch;
    window.fetch = (url, opts) => String(url).endsWith("/access")
      ? Response.json({ error: "Eva could not save this." }, { status: 500 }) : fetchAccess(url, opts);
    rule("danger", "allow").click();
    await waitForState(() => page(gh).textContent.includes("Eva could not save this."), "the error of a save");
    if (!on("danger", "ask") || on("danger", "allow")) issues.push("a failed save looks saved");
    window.fetch = fetchAccess;

    location.hash = "#/plugins?app=" + linear;
    await waitForState(() => page(linear)?.textContent.includes("Eva has not seen its tools yet"), "an app without a list");
    if (rule("reads", "allow")) issues.push("an unknown tool list showed choices");

    let fail = true;
    window.fetch = (url, opts) => fail && String(url).endsWith("/tools")
      ? Response.json({ error: "Eva could not read this." }, { status: 500 }) : fetchAccess(url, opts);
    location.hash = "#/plugins?app=" + gh;
    const again = await waitForState(() => [...page(gh)?.querySelectorAll("button") || []].find(b => b.textContent === "Try again"), "a way on after an error");
    if (rule("reads", "allow")) issues.push("choices without an answer of Eva");
    fail = false;
    again.click();
    await waitForState(() => on("reads", "allow"), "the rows after an error");
    document.querySelector('[data-rule-of="changes"] .app-rule-open').click();
    if (!on("tool:create_issue", "off")) issues.push("the saved choice is gone");
    window.fetch = fetchAccess;
    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
"##;
    run_headless_driver(
        browser_bin,
        "#/plugins",
        "/plugin-tools-e2e-driver.js",
        driver_js,
        "plugin-tools-e2e-result",
        &[("1280,800", false), ("390,844", true)],
        9000,
    );
}

#[test]
fn plugin_account_optional_fields_clear_only_on_explicit_edits_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping plugin edit check: no headless browser installed");
        return;
    };
    let driver = r##"
    const search = await waitForState(() => document.getElementById("plugins-search-input"), "plugins");
    const root = search.closest(".view").parentElement;
    const { renderPlugins } = await import("/ui/view-plugins.js");
    const path = "/Applications/Blender.app/Contents/MacOS/Blender";
    const id = "a1b2c3d4e5f60008";
    const account = {
      id, label: "Studio", ready: true, fields: { blender_path: path, region: "west", mode: "demo" },
      enabled_harnesses: ["omp"], read_only: true, allowed_tools: ["inspect"],
    };
    const plugin = {
      id: "blender", label: "Blender", added: true, accounts: [account], setup_steps: ["Example " + path],
      fields: [
        { key: "blender_path", label: "Program", help: "Example " + path },
        { key: "region", label: "Region" }, { key: "empty", label: "Optional" },
        { key: "mode", label: "Mode", required: true }, { key: "key", label: "Key", secret: true },
      ],
    };
    let submitted;
    const drafts = {};
    const render = (app) => renderPlugins(root, {
      app, pluginsData: { plugins: [plugin] }, expandedPluginIds: new Set(["blender"]),
      pluginFormOpenIds: new Set(["blender"]), pluginEditAccountId: id, pluginFormDrafts: drafts, pluginFormErrors: {},
      onChangeAccountDraft: (key, state) => { drafts[key] = state; },
      onSubmitAccountForm: (_, body) => { submitted = body; },
    });
    const type = (key, value, target = id) => {
      const field = document.getElementById("plugin-form-" + target + "-f-" + key);
      field.value = value;
      field.dispatchEvent(new Event("input", { bubbles: true }));
    };
    const save = (target = id) => {
      submitted = null;
      render(target === id ? id : "");
      root.querySelector('[data-plugin-save-account="' + target + '"]').click();
      return submitted;
    };
    render("");
    const paths = root.querySelectorAll(".plugin-setup-steps, .plugin-setup-grid .hint");
    if (paths.length !== 2) issues.push("missing long path instructions or field hints");
    for (const el of paths) {
      if (!el.clientWidth || el.scrollWidth > el.clientWidth + 1 || el.getBoundingClientRect().right > innerWidth + 1) {
        issues.push("long path overflow in " + el.className);
      }
    }
    type("mode", "demo", "blender");
    if (Object.hasOwn(save("blender").fields, "blender_path")) issues.push("empty field sent on create");
    render(id);
    if (save().fields.blender_path !== path) issues.push("unchanged path lost");
    type("blender_path", "   ");
    type("empty", " ");
    type("key", " ");
    // A refresh can populate a field that was empty when the draft was made.
    // The draft must not clear the new value.
    account.fields.empty = "arrived later";
    render(id);
    const cleared = save();
    if (cleared.fields.blender_path !== "" || cleared.fields.region !== "west" ||
        Object.hasOwn(cleared.fields, "empty") || Object.keys(cleared.secrets).length ||
        ["read_only", "enabled_harnesses"].some((key) => Object.hasOwn(cleared, key))) {
      issues.push("clear should affect only the saved optional field");
    }
    type("blender_path", "  /usr/bin/blender  ");
    if (save().fields.blender_path !== "/usr/bin/blender") issues.push("replacement lost after clear");
    type("region", "");
    if (save().fields.region !== "") issues.push("optional text did not clear");
    type("key", "  demo replacement  ");
    if (save().secrets.key !== "demo replacement") issues.push("explicit replacement lost");
    type("mode", " ");
    if (!save()._validationError) issues.push("blank required field accepted");
"##;
    run_headless_driver(
        browser_bin,
        "#/plugins",
        "/plugin-fields-driver.js",
        driver,
        "plugin-fields-result",
        &[("375,812", true), ("1280,800", false)],
        6000,
    );
}

#[test]
fn a_new_account_opens_its_page_and_its_form_asks_for_no_permissions_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let driver_js = r##"
    const gh = "a1b2c3d4e5f60001";
    const page = (id) => document.querySelector('[data-app-page="' + id + '"]');
    const form = (id) => document.querySelector('[data-plugin-account-form="' + id + '"]');
    const catalogue = async () => (await (await fetch("/api/local/plugins")).json()).plugins;
    const originalFetch = window.fetch;
    const sent = [];
    window.fetch = (url, opts = {}) => {
      if (opts.method && opts.method !== "GET") sent.push([opts.method, new URL(url, location.href).pathname, JSON.parse(opts.body || "{}")]);
      return originalFetch(url, opts);
    };
    const summary = await waitForState(() => document.querySelector('[data-plugin-id="calendar"] > summary'), "a service of the catalogue");
    summary.click();
    const add = await waitForState(() => form("calendar"), "new account form");
    if (add.querySelector('input[type="checkbox"]')) issues.push("a new account asks for permissions");
    const name = document.getElementById("plugin-form-calendar-label");
    name.value = "Team dates";
    name.dispatchEvent(new Event("input", { bubbles: true }));
    add.querySelector("button[type=submit]").click();
    await waitForState(() => location.hash.startsWith("#/plugins?app="), "the page of the new account");
    const id = location.hash.split("=")[1];
    await waitForState(() => page(id)?.querySelector("h1")?.textContent === "Team dates", "its name");
    if (Object.keys(sent[0][2]).sort().join() !== "fields,label,secrets,service" || !sent[1][1].endsWith("/" + id + "/check") || sent.length !== 2) {
      issues.push("a new account sent more than its name: " + JSON.stringify(sent));
    }
    if (!page(id).querySelector(".app-who").textContent.includes("All agents")) issues.push("a new app is not on for the agents");

    // A choice for one app reaches no other account and no other program.
    location.hash = "#/plugins";
    (await waitForState(() => document.querySelector('[data-your-plugin="' + gh + '"] a'), "the GitHub example")).click();
    await waitForState(() => page(gh)?.querySelector('[data-rule-of="changes"] [data-rule="allow"]'), "its rows");
    page(gh).querySelector('[data-rule-of="changes"] [data-rule="allow"]').click();
    await waitForState(() => page(gh).querySelector('[data-rule-of="changes"] [data-rule="allow"][aria-pressed="true"]'), "a saved choice");
    const before = (await catalogue()).find((p) => p.id === "github").accounts[0];
    if (!before.allowed_tools.includes("create_issue") || before.enabled_harnesses.join() !== "eva,freehand") {
      issues.push("the choice went elsewhere: " + JSON.stringify(before));
    }
    window.fetch = originalFetch;
    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow in account settings");
    }
"##;
    run_headless_driver(
        browser_bin,
        "#/plugins",
        "/plugin-account-driver.js",
        driver_js,
        "plugin-account-result",
        &[("1280,800", false), ("390,844", true)],
        9000,
    );
}

#[test]
fn chat_inline_approval_what_eva_did_and_lists_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
    const input = await waitForState(
      () => document.querySelector(".chat-thread-item") && document.getElementById("chat-send-btn")?.disabled === false && document.getElementById("chat-input"),
      "chat composer and threads ready",
    );
    const decided = [];
    const origFetch = window.fetch.bind(window);
    window.fetch = (url, init) => {
      if (String(url?.url || url).endsWith("/api/approvals/apr-harness-wait-01/decide")) decided.push(JSON.parse(init.body));
      return origFetch(url, init);
    };
    input.value = "Run check that needs approval and wait";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("chat-send-btn")?.click();

    // Wait for inline approval card (preview server holds the SSE stream until decided)
    const cardSelector = '.approval-card.is-inline[data-approval-id="apr-harness-wait-01"]';
    const inlineCard = await waitForState(
      () => document.querySelector(cardSelector),
      "inline approval card in chat",
    );
    if (inlineCard) {
      const actionBox = inlineCard.querySelector(".ask-command, .approval-action-box");
      if (!actionBox || !actionBox.textContent.includes("cargo test --workspace -- --nocapture --test-threads=1")) {
        issues.push("inline approval missing full command text");
      }
      const ws = getComputedStyle(actionBox).whiteSpace;
      if (ws !== "pre-wrap") issues.push("approval action box white-space is " + ws);
      if (actionBox?.textContent.includes("Command:")) issues.push("command box still contains 'Command:' inside");
      if (inlineCard.querySelector('[data-action="approve-session"]')) {
        issues.push("general cargo command must not offer a repeat session permission");
      }

      // Deny is one press.
      const denyBtn = Array.from(inlineCard.querySelectorAll("button")).find((b) => b.textContent.trim() === "Deny");
      denyBtn?.click();
      // The answer goes to Eva, and the question leaves nothing of its own behind.
      await waitForState(() => decided.length && !document.querySelector(cardSelector), "the answered card is gone");
      if (JSON.stringify(decided) !== JSON.stringify([{ decision: "decline" }])) {
        issues.push("the answer: " + JSON.stringify(decided));
      }
    }

    // The card goes away while the provider is still streaming.
    // Assert the persisted answer, never the transient progress summary.
    await waitForState(
      () => !document.getElementById("chat-streaming-msg") &&
        document.querySelector(".chat-msg.is-assistant details.chat-steps"),
      "final assistant message after the approval",
    );
    // Verify "What Eva did" under the assistant answer
    const whatDid = await waitForState(
      () => document.querySelector(".chat-msg.is-assistant details.chat-steps"),
      "What Eva did details under answer",
    );
    if (whatDid) {
      const sumText = whatDid.querySelector("summary")?.textContent || "";
      if (sumText !== "Read 1 page, opened 1 skill, 1 step failed") {
        issues.push("unexpected What Eva did summary: " + sumText);
      }
      whatDid.querySelector("summary")?.click();
      const listText = whatDid.textContent || "";
      if (!listText.includes("Failed")) issues.push("missing failed mark in What Eva did");
      if (!listText.includes("and 2 more")) issues.push("missing 'and 2 more' from tools_used_omitted");
    }

    // Verify Markdown lists have visible bullets & numbers
    const ulList = await waitForState(
      () => document.querySelector(".chat-msg.is-assistant ul.md-list"),
      "ul.md-list in assistant answer",
    );
    const olList = await waitForState(
      () => document.querySelector(".chat-msg.is-assistant ol.md-list"),
      "ol.md-list in assistant answer",
    );
    if (!ulList || getComputedStyle(ulList).listStyleType !== "disc") {
      issues.push("ul.md-list missing disc marker: " + (ulList ? getComputedStyle(ulList).listStyleType : "missing"));
    }
    if (!olList || getComputedStyle(olList).listStyleType !== "decimal") {
      issues.push("ol.md-list missing decimal marker: " + (olList ? getComputedStyle(olList).listStyleType : "missing"));
    }

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/",
        "/chat-inline-e2e-driver.js",
        driver_js,
        "chat-inline-e2e-result",
        &[("1280,800", false), ("390,844", true)],
        9000,
    );
}

#[test]
fn chat_approvals_unanswered_packs_and_sizes_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    let driver_js = r##"
const issues = [];
function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }
async function waitFor(fn, label, ms = 25000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    try {
      const v = fn();
      if (v) return v;
    } catch (_err) {}
    await sleep(30);
  }
  issues.push("timeout: " + label);
  return null;
}

const origFetch = window.fetch.bind(window);
let ownModelPayload = null;
let releaseForgeStream = null;
window.fetch = async (url, init) => {
  const u = typeof url === "string" ? url : (url && url.url) || "";
  if (u.includes("/api/local/packs/daily-helper/setup") && init && init.body) {
    try {
      ownModelPayload = JSON.parse(init.body);
    } catch (_err) {}
  }
  if (u.includes("/api/dots/forge/chat/stream")) {
    // Seed the real approval card on the preview server first via a quick non-blocking call,
    // then stream SSE events deterministically so we can test mid-stream Stop + one-click Approve.
    const bodyObj = init && init.body ? JSON.parse(init.body) : {};
    const tid = bodyObj.thread_id || "th-forge-1";
    const cardPayload = JSON.stringify({
      tool: "run_command",
      summary: "Run a command in demo-repo",
      detail: "cargo test --workspace -- --nocapture --test-threads=1",
      workspace: "/home/user/demo-repo",
      dot_id: "forge",
      thread_id: tid,
      turn_id: "turn-forge-wait",
    });
    window.__forgeCard = {
      id: "apr-harness-wait-01",
      source_dot: "forge",
      kind: "harness_tool",
      title: "Run a command in demo-repo",
      body: "Command:\ncargo test --workspace -- --nocapture --test-threads=1",
      action_payload_json: cardPayload,
      status: "pending",
      created_at: "2026-12-03T16:39:00Z",
    };
    const enc = new TextEncoder();
    const stream = new ReadableStream({
      start(controller) {
        const send = (ev, data) => {
          controller.enqueue(enc.encode("event: " + ev + "\ndata: " + JSON.stringify(data) + "\n\n"));
        };
        send("activity", {
          turn_id: "turn-forge-wait",
          dot_id: "forge",
          thread_id: tid,
          seq: 1,
          state: "approval",
          approval_id: "apr-harness-wait-01",
          running: true,
          step: "Waiting for your approval",
          tool: "run_command",
        });
        releaseForgeStream = () => {
          send("chunk", { delta: "Tests passed cleanly." });
          send("reply", {
            reply: {
              id: 901,
              dot_id: "forge",
              thread_id: tid,
              sender: "assistant",
              content: "Tests passed cleanly.",
              created_at: "2026-12-03T16:40:03Z",
            },
          });
          controller.close();
        };
      },
    });
    return new Response(stream, {
      status: 200,
      headers: { "Content-Type": "text/event-stream; charset=utf-8" },
    });
  }
  if (u.endsWith("/api/approvals/apr-harness-wait-01") && window.__forgeCard) {
    return new Response(JSON.stringify({ approval: window.__forgeCard }), {
      status: 200,
      headers: { "Content-Type": "application/json" },
    });
  }
  if (u.endsWith("/api/approvals/apr-harness-wait-01/decide") && window.__forgeCard) {
    const bodyObj = init && init.body ? JSON.parse(init.body) : {};
    window.__forgeCard = {
      ...window.__forgeCard,
      status: bodyObj.decision === "approve" ? "approved" : "declined",
      decided_at: "2026-12-03T16:41:00Z",
    };
    if (releaseForgeStream) {
      const fn = releaseForgeStream;
      releaseForgeStream = null;
      setTimeout(fn, 20);
    }
    return new Response(JSON.stringify({ ok: true, status: window.__forgeCard.status, card: window.__forgeCard }), {
      status: 200,
      headers: { "Content-Type": "application/json" },
    });
  }
  if (u.includes("/api/approvals?status=all") && window.__forgeCard) {
    const resp = await origFetch(url, init);
    const data = await resp.json();
    const list = Array.isArray(data.approvals) ? data.approvals.filter((a) => a.id !== "apr-harness-wait-01") : [];
    list.push(window.__forgeCard);
    return new Response(JSON.stringify({ ...data, approvals: list }), {
      status: 200,
      headers: { "Content-Type": "application/json" },
    });
  }
  if (u.includes("/api/dots/forge/messages") && window.__forgeCard && window.__forgeCard.status !== "pending") {
    const resp = await origFetch(url, init);
    const data = await resp.json();
    const msgs = Array.isArray(data.messages) ? [...data.messages] : [];
    if (!msgs.some((m) => m.id === 901)) {
      msgs.push(
        { id: 900, dot_id: "forge", thread_id: "th-forge-1", sender: "user", content: "Run command and wait for approval", created_at: "2026-12-03T16:38:59Z" },
        { id: 901, dot_id: "forge", thread_id: "th-forge-1", sender: "assistant", content: "Tests passed cleanly.", created_at: "2026-12-03T16:40:03Z" },
      );
    }
    return new Response(JSON.stringify({ ...data, messages: msgs }), {
      status: 200,
      headers: { "Content-Type": "application/json" },
    });
  }
  return origFetch(url, init);
};

(async () => {
  try {
    // 1. Models view uses decimal 1-decimal-place sizes (9_126_805_504 -> 9.1 GB, 3_435_973_836 -> 3.4 GB)
    window.location.hash = "#/models?tab=local";
    await waitFor(() => document.querySelector(".rec-card") && document.querySelector(".model-meta-row"), "models view");
    const modelsText = document.getElementById("main-content")?.textContent || "";
    if (!modelsText.includes("Size: 9.1 GB") || !modelsText.includes("Size: 3.4 GB")) {
      issues.push("models sizes not decimal 1-decimal: " + modelsText.slice(0, 300));
    }

    // 2. Packs: existing_server quiet second choice sends download_own_model: true
    window.location.hash = "#/packs";
    const ownModelBtn = await waitFor(
      () => document.querySelector('.pack-card[data-pack-id="daily-helper"] .pack-own-model-btn'),
      "daily-helper own-model button",
    );
    if (ownModelBtn) {
      ownModelBtn.click();
      await waitFor(() => document.getElementById("pack-active-job"), "daily-helper setup job started");
      if (!ownModelPayload || ownModelPayload.download_own_model !== true) {
        issues.push("expected download_own_model: true in setup request, got " + JSON.stringify(ownModelPayload));
      }
      const stopJobBtn = document.getElementById("pack-job-stop-btn");
      if (stopJobBtn && !stopJobBtn.disabled) {
        stopJobBtn.click();
        await waitFor(() => document.getElementById("pack-active-job")?.textContent.includes("Stopped"), "job stopped");
      }
    }

    // 3. Chat: Builder thread has an unanswered question -> "No answer was written"
    window.location.hash = "#/";
    await waitFor(() => document.getElementById("chat-input"), "chat ready");

    async function openAgentChat(name) {
      if (document.body.dataset.rail === "away") {
        document.getElementById("chat-threads-btn")?.click();
        await waitFor(() => document.body.dataset.rail === "over", "rail drawer for " + name);
      }
      const row = await waitFor(
        () => Array.from(document.querySelectorAll("#one-list a.chat-thread-item"))
          .find((a) => a.querySelector("small")?.textContent.trim() === name),
        "list row for " + name,
      );
      row?.click();
    }

    await openAgentChat("Builder");
    const noAnswer = await waitFor(() => document.querySelector(".chat-no-answer"), "No answer was written line");
    if (!noAnswer || noAnswer.textContent.trim() !== "No answer was written") {
      issues.push("expected 'No answer was written' under unanswered question");
    }

    // 4. Chat with Forge: one-click Approve mid-stream, Stop button while waiting, agent naming, command label above box, persists after refresh
    await openAgentChat("Forge");
    await waitFor(
      () => (document.getElementById("chat-input")?.placeholder || "").includes("Forge")
        && document.getElementById("chat-send-btn")?.disabled === false
        && Array.from(document.querySelectorAll(".chat-thread-item.is-active")).some((el) => (el.textContent || "").includes("Build checks")),
      "Forge composer and active Build checks thread",
    );

    const input = document.getElementById("chat-input");
    input.value = "Run command and wait for approval";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("chat-send-btn")?.click();

    const waitCard = await waitFor(
      () => document.querySelector('.approval-card.is-inline[data-approval-id="apr-harness-wait-01"]'),
      "inline waiting card for Forge",
    );
    if (waitCard) {
      // Stop button usable and descriptive while waiting
      const stopBtn = document.getElementById("chat-stop-btn");
      if (!stopBtn || stopBtn.disabled) {
        issues.push("Stop button missing or disabled while waiting for approval");
      } else {
        const stopText = stopBtn.textContent.trim();
        const stopTitle = stopBtn.getAttribute("title") || "";
        const stopAria = stopBtn.getAttribute("aria-label") || "";
        if (!stopText.includes("Stop") || !stopTitle.includes("approval") || !stopAria.includes("approval")) {
          issues.push("Stop button missing descriptive text/title/aria while waiting: " + stopText + " / " + stopTitle);
        }
      }

      // Plain question card: deed title, full command, folder as title attribute, no redundant lines
      const cardText = waitCard.textContent || "";
      if (waitCard.querySelector(".approval-card-title")?.textContent.trim() !== "Run a command?") {
        issues.push("expected plain command title in card: " + cardText);
      }
      if (cardText.includes("From: Forge") || cardText.includes("Approving will let")) {
        issues.push("redundant lines still in card: " + cardText);
      }
      const cmdBox = waitCard.querySelector(".ask-command, .approval-action-box.is-command");
      if (!cmdBox || !cmdBox.textContent.includes("cargo test --workspace") || cmdBox.textContent.includes("Command:")) {
        issues.push("command box missing full command or contains 'Command:' inside");
      }

      // One click on "Allow once" (no second Confirm approve step!)
      const approveBtn = Array.from(waitCard.querySelectorAll("button")).find((b) => b.textContent.trim() === "Allow once");
      if (!approveBtn) {
        issues.push("missing the Allow once button on waiting card");
      } else {
        approveBtn.click();
        await waitFor(
          () => !document.querySelector('.approval-card.is-inline[data-approval-id="apr-harness-wait-01"]'),
          "the card leaves at once after one click",
        );
      }
    }

    // Wait for stream to complete and answer to arrive
    await waitFor(() => !document.getElementById("chat-streaming-msg") && document.getElementById("chat-send-btn"), "stream finished");

    // Nothing of the answered question stays in the chat, also not after the answer arrived.
    const leftover = () => document.querySelector('.approval-card.is-inline[data-approval-id="apr-harness-wait-01"]') ||
      /you approved|approving will/i.test(document.querySelector(".chat-thread")?.innerText || "");
    if (leftover()) issues.push("the answered card came back after the stream completed");

    // Trigger a refresh (simulating reload): still nothing.
    document.getElementById("refresh-btn")?.click();
    await waitFor(() => !document.getElementById("refresh-btn")?.disabled, "refreshed");
    if (leftover()) {
      issues.push("the answered card came back after a refresh");
    }

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
  } catch (err) {
    issues.push("exception: " + String(err && err.stack ? err.stack : err));
  }

  const out = document.createElement("div");
  out.id = "fixes-e2e-result";
  out.hidden = true;
  out.textContent = issues.length ? "FAIL: " + issues.join(" | ") : "PASS";
  document.body.append(out);
})();
"##;

    let mut session = launch_cdp_session(browser_bin);
    for (viewport, dark) in [
        ("1280,800", false),
        ("1280,800", true),
        ("390,844", false),
        ("390,844", true),
    ] {
        let (w, h) = parse_viewport(viewport);
        let handle = preview_with_driver(PreviewScenario::Default, "/fixes-e2e-driver.js", driver_js.to_string());
        let url = format!("http://{}/#/models", handle.addr());
        let wait_res = session.open_and_wait(
            &url,
            w,
            h,
            dark,
            r#"document.getElementById("fixes-e2e-result")?.textContent || """#,
            "fixes-e2e-result",
            DEFAULT_STATE_WAIT_TIMEOUT,
        );
        handle.stop();
        let result_val = wait_res
            .unwrap_or_else(|err| panic!("fixes E2E failed for {viewport} dark={dark}: {err}"));
        let result = result_val.as_str().unwrap_or("");
        assert_eq!(result, "PASS", "fixes E2E failed for {viewport} dark={dark}: {result}");
    }
    drop(session);
}

#[test]
fn preview_serves_custom_routines_routes() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // GET /api/routines/custom
    let (status, _, body) = http_get(addr, "/api/routines/custom");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let list: Value = serde_json::from_str(&body).expect("valid routines list JSON");
    assert_eq!(list["limit"], 50);
    assert_eq!(list["timezone"], "UTC");
    assert!(list["routines"].as_array().unwrap().len() >= 3);

    // POST /api/routines/custom/draft (clear schedule)
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom/draft",
        r#"{"text":"Every weekday at 07:30, check overnight runs"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let drafted: Value = serde_json::from_str(&body).expect("valid draft JSON");
    assert_eq!(drafted["unsure"], false);
    assert_eq!(drafted["understood"], "Weekdays at 07:30");
    assert_eq!(drafted["routine"]["schedule"]["kind"], "weekdays");
    assert_eq!(drafted["routine"]["schedule"]["time"], "07:30");
    assert_eq!(drafted["capabilities"]["warning"], false);
    assert_eq!(drafted["capabilities"]["has_folder"], false);
    assert_eq!(drafted["capabilities"]["can_run_commands"], false);
    assert!(drafted["capabilities"]["note"]
        .as_str()
        .unwrap_or("")
        .contains("no folder of yours and cannot run commands"));

    // POST /api/routines/custom/draft naming ~/notes -> warning: true
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom/draft",
        r#"{"text":"Every morning at 8, tell me what is on my todo list in ~/notes"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let warn_draft: Value = serde_json::from_str(&body).expect("valid warn draft JSON");
    assert_eq!(warn_draft["capabilities"]["warning"], true);
    assert!(warn_draft["capabilities"]["note"]
        .as_str()
        .unwrap_or("")
        .contains("no folder of yours and cannot run commands"));

    // POST /api/routines/custom/capabilities
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom/capabilities",
        r#"{"agent":"eva","prompt":"Run the tests","schedule":{"kind":"daily","time":"08:00"},"plugins":[],"sites":[]}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let cap_res: Value = serde_json::from_str(&body).expect("valid capabilities JSON");
    assert_eq!(cap_res["warning"], true);
    assert_eq!(cap_res["can_run_commands"], false);

    // POST /api/routines/custom/draft (after_run: failed, any, done)
    for (prompt, expected_when, expected_understood) in [
        (
            "when a run fails, read its report and tell me what went wrong",
            "failed",
            "After a Work run fails",
        ),
        (
            "after every run, summarize what changed",
            "any",
            "After each Work run",
        ),
        (
            "whenever a run succeeds, summarize the outcome",
            "done",
            "After a Work run succeeds",
        ),
    ] {
        let payload = serde_json::json!({ "text": prompt }).to_string();
        let (status, _, body) = http_post(addr, "/api/routines/custom/draft", &payload);
        assert_eq!(status, "HTTP/1.1 200 OK");
        let after_draft: Value = serde_json::from_str(&body).expect("valid after_run draft JSON");
        assert_eq!(after_draft["unsure"], false, "prompt={prompt}");
        assert_eq!(after_draft["understood"], expected_understood, "prompt={prompt}");
        assert_eq!(after_draft["routine"]["schedule"]["kind"], "after_run");
        assert_eq!(after_draft["routine"]["schedule"]["when"], expected_when);
    }

    // POST /api/routines/custom/draft (unsure schedule -> manual)
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom/draft",
        r#"{"text":"Check build status in demo-repo"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let unsure_draft: Value = serde_json::from_str(&body).expect("valid unsure draft JSON");
    assert_eq!(unsure_draft["unsure"], true);
    assert_eq!(unsure_draft["understood"], "By hand");
    assert_eq!(unsure_draft["routine"]["schedule"]["kind"], "manual");

    // POST /api/routines/custom (400 with field for invalid after_run.when)
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom",
        r#"{"name":"Watch runs","prompt":"Read report","schedule":{"kind":"after_run","when":"bogus"}}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let bad_after: Value = serde_json::from_str(&body).expect("valid 400 JSON");
    assert_eq!(bad_after["field"], "schedule");

    // POST /api/routines/custom (201 Created for after_run, no next_run_at)
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom",
        r#"{"name":"Run watcher","prompt":"Summarize finished runs","agent":"eva","schedule":{"kind":"after_run","when":"failed"},"enabled":true,"plugins":[]}"#,
    );
    assert_eq!(status, "HTTP/1.1 201 Created");
    let after_created: Value = serde_json::from_str(&body).expect("valid after_run created JSON");
    let after_id = after_created["id"].as_str().expect("after_run id").to_string();
    assert_eq!(after_created["schedule"]["kind"], "after_run");
    assert_eq!(after_created["schedule"]["when"], "failed");
    assert!(after_created.get("next_run_at").is_none());

    // PUT /api/routines/custom/{id} updating after_run when -> still no next_run_at
    let (status, _, body) = http_put(
        addr,
        &format!("/api/routines/custom/{after_id}"),
        r#"{"name":"Run watcher","prompt":"Summarize finished runs","agent":"eva","schedule":{"kind":"after_run","when":"done"},"enabled":true,"plugins":[]}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let after_updated: Value = serde_json::from_str(&body).expect("valid after_run updated JSON");
    assert_eq!(after_updated["schedule"]["kind"], "after_run");
    assert_eq!(after_updated["schedule"]["when"], "done");
    assert!(after_updated.get("next_run_at").is_none());

    let (status, _, _) = http_request(addr, "DELETE", &format!("/api/routines/custom/{after_id}"), None);
    assert_eq!(status, "HTTP/1.1 200 OK");

    // POST /api/routines/custom (400 with field)
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom",
        r#"{"name":"","prompt":"Do something","schedule":{"kind":"manual"}}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let bad: Value = serde_json::from_str(&body).expect("valid 400 JSON");
    assert_eq!(bad["field"], "name");
    assert!(bad["error"].as_str().unwrap_or("").len() > 3);

    // POST /api/routines/custom (201 Created)
    let (status, _, body) = http_post(
        addr,
        "/api/routines/custom",
        r#"{"name":"Evening check","prompt":"Summarize demo-repo status","agent":"eva","schedule":{"kind":"daily","time":"18:00"},"enabled":true,"plugins":["github"]}"#,
    );
    assert_eq!(status, "HTTP/1.1 201 Created");
    let created: Value = serde_json::from_str(&body).expect("valid created routine JSON");
    let new_id = created["id"].as_str().expect("created id").to_string();
    assert_eq!(created["name"], "Evening check");
    assert!(created["next_run_at"].as_str().is_some());

    // PUT /api/routines/custom/{id}
    let (status, _, body) = http_put(
        addr,
        &format!("/api/routines/custom/{new_id}"),
        r#"{"name":"Evening check updated","prompt":"Summarize demo-repo status","agent":"scout","schedule":{"kind":"every_hours","hours":4},"enabled":false,"plugins":[]}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let updated: Value = serde_json::from_str(&body).expect("valid updated routine JSON");
    assert_eq!(updated["name"], "Evening check updated");
    assert_eq!(updated["enabled"], false);
    assert!(updated.get("next_run_at").is_none());

    // POST /api/routines/custom/{id}/run (202) and second run (409)
    let (status, _, body) = http_post(addr, &format!("/api/routines/custom/{new_id}/run"), "{}");
    assert_eq!(status, "HTTP/1.1 202 Accepted");
    let run_res: Value = serde_json::from_str(&body).expect("valid run JSON");
    assert_eq!(run_res["run"]["outcome"], "running");

    let (status, _, _) = http_post(addr, &format!("/api/routines/custom/{new_id}/run"), "{}");
    assert_eq!(status, "HTTP/1.1 409 Conflict");

    // POST /api/routines/custom/{id}/stop
    let (status, _, body) = http_post(addr, &format!("/api/routines/custom/{new_id}/stop"), "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let stop_res: Value = serde_json::from_str(&body).expect("valid stop JSON");
    assert_eq!(stop_res["run"]["outcome"], "stopped");

    // GET /api/routines/custom/{id}/runs?limit=20
    let (status, _, body) = http_get(addr, &format!("/api/routines/custom/{new_id}/runs?limit=20"));
    assert_eq!(status, "HTTP/1.1 200 OK");
    let runs_res: Value = serde_json::from_str(&body).expect("valid runs JSON");
    assert_eq!(runs_res["runs"].as_array().unwrap().len(), 1);

    // DELETE /api/routines/custom/{id}
    let (status, _, body) = http_request(addr, "DELETE", &format!("/api/routines/custom/{new_id}"), None);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let del_res: Value = serde_json::from_str(&body).expect("valid delete JSON");
    assert_eq!(del_res["ok"], true);

    // Unknown id -> 404
    let (status, _, _) = http_get(addr, "/api/routines/custom/no-such-id/runs?limit=20");
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    handle.stop();
}

#[test]
fn routines_and_chat_declined_e2e_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping routines_and_chat_declined_e2e_in_headless_browser: no headless browser installed");
        return;
    };

    let driver_js = r##"
(async () => {
  const issues = [];
  function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }
  async function waitFor(fn, label, ms = 25000) {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      const v = fn();
      if (v) return v;
      await sleep(30);
    }
    issues.push("timeout: " + label);
    return null;
  }

  try {
    // 1. Routines list, toggle, run now / stop, expand runs, Open in Chat
    await waitFor(
      () => document.querySelector("#main-content h1")?.textContent.trim() === "Routines"
        && document.querySelector('.routine-card[data-routine-id="rt-morning"]'),
      "routines loaded",
    );

    const lede = document.querySelector(".lede")?.textContent || "";
    if (!lede.includes("A routine can read, but it can’t change anything or run commands.")) {
      issues.push("unexpected Routines lede: " + lede);
    }

    // Expand rt-morning and verify run history, outcomes, what Eva did, refused, and Open in Chat
    document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-toggle').click();
    await waitFor(
      () => document.querySelectorAll('.routine-card[data-routine-id="rt-morning"] .routine-run-item').length === 3,
      "3 runs for rt-morning",
    );
    const detailText = document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-detail').textContent || "";
    if (!detailText.includes("Missed while Eva was off")) {
      issues.push("missing missed outcome text");
    }
    if (!detailText.includes("Did not run a shell command because routines only read.")) {
      issues.push("missing refused step text");
    }
    if (!document.querySelector('.routine-card[data-routine-id="rt-morning"] details.chat-steps')) {
      issues.push("missing what Eva did inside routine run");
    }

    // Run now -> Running with Stop -> Stop -> Stopped
    const runNowBtn = Array.from(document.querySelectorAll('.routine-card[data-routine-id="rt-morning"] .routine-row-controls button'))
      .find((b) => b.textContent.trim() === "Run now");
    if (!runNowBtn) {
      issues.push("missing Run now button");
    } else {
      runNowBtn.click();
      await waitFor(
        () => Array.from(document.querySelectorAll('.routine-card[data-routine-id="rt-morning"] .routine-row-controls button'))
          .some((b) => b.textContent.trim() === "Stop"),
        "Stop button after Run now",
      );
      const stopBtn = Array.from(document.querySelectorAll('.routine-card[data-routine-id="rt-morning"] .routine-row-controls button'))
        .find((b) => b.textContent.trim() === "Stop");
      stopBtn.click();
      await waitFor(
        () => (document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-outcome')?.textContent || "").includes("Stopped"),
        "Stopped outcome after Stop",
      );
    }

    // Toggle switch off
    const sw = document.getElementById("routine-enable-rt-morning");
    if (!sw || !sw.checked) {
      issues.push("expected rt-morning switch checked initially");
    } else {
      sw.click();
      await waitFor(
        () => document.getElementById("routine-enable-rt-morning")?.checked === false,
        "switch turned off",
      );
    }

    // Create a new routine: unsure schedule + 400 field error + save
    document.getElementById("routines-new-btn").click();
    await waitFor(() => document.getElementById("routine-draft-input"), "draft input visible");
    const draftInput = document.getElementById("routine-draft-input");
    draftInput.value = "Check build status in demo-repo";
    draftInput.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-draft-continue").click();
    await waitFor(() => document.getElementById("routine-editor-form"), "editor form after draft");
    if (!document.querySelector(".routine-unsure-note")) {
      issues.push("expected unsure schedule note when draft is unsure");
    }
    // Clear name to trigger 400 with field: "name"
    const nameInput = document.getElementById("routine-field-name");
    nameInput.value = "";
    nameInput.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-save-btn").click();
    await waitFor(
      () => document.getElementById("routine-field-name")?.getAttribute("aria-invalid") === "true",
      "name field marked invalid on 400",
    );
    const nameErr = document.querySelector("#routine-editor-form .field-error")?.textContent || "";
    if (!nameErr.includes("name")) {
      issues.push("expected field error message for name, got: " + nameErr);
    }
    // Fill name and save
    nameInput.value = "Build status check";
    nameInput.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-save-btn").click();
    await waitFor(
      () => Array.from(document.querySelectorAll(".routine-row-name")).some((n) => n.textContent.trim() === "Build status check"),
      "created routine appears in list",
    );

    // Edit and Delete with confirmation
    const createdCard = Array.from(document.querySelectorAll(".routine-card"))
      .find((c) => c.querySelector(".routine-row-name")?.textContent.trim() === "Build status check");
    const createdId = createdCard.getAttribute("data-routine-id");
    createdCard.querySelector(".routine-row-toggle").click();
    await waitFor(
      () => document.querySelector('.routine-card[data-routine-id="' + createdId + '"] .routine-detail'),
      "created routine detail open",
    );
    const editBtn = Array.from(
      document.querySelectorAll('.routine-card[data-routine-id="' + createdId + '"] .routine-detail-actions button'),
    ).find((b) => b.textContent.trim() === "Edit");
    editBtn.click();
    await waitFor(() => document.getElementById("routine-editor-form"), "edit form open");
    document.getElementById("routine-field-name").value = "Build status check v2";
    document.getElementById("routine-field-name").dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-save-btn").click();
    await waitFor(
      () => Array.from(document.querySelectorAll(".routine-row-name")).some((n) => n.textContent.trim() === "Build status check v2"),
      "edited routine name updated",
    );

    // Delete every routine to verify confirm prompt AND empty state
    while (document.querySelector(".routine-card")) {
      const card = document.querySelector(".routine-card");
      const rid = card.getAttribute("data-routine-id");
      if (!card.querySelector(".routine-detail")) {
        card.querySelector(".routine-row-toggle").click();
        await waitFor(() => document.querySelector('.routine-card[data-routine-id="' + rid + '"] .routine-detail'), "open for delete");
      }
      const delBtn = Array.from(document.querySelectorAll('.routine-card[data-routine-id="' + rid + '"] .routine-detail-actions button'))
        .find((b) => b.textContent.trim() === "Delete");
      delBtn.click();
      await waitFor(() => document.querySelector('.routine-card[data-routine-id="' + rid + '"] .routine-delete-confirm'), "delete confirm");
      const confirmBtn = Array.from(document.querySelectorAll('.routine-card[data-routine-id="' + rid + '"] .routine-delete-confirm button'))
        .find((b) => b.textContent.trim() === "Delete routine");
      confirmBtn.click();
      await waitFor(() => !document.querySelector('.routine-card[data-routine-id="' + rid + '"]'), "routine removed");
    }

    // Empty state: "No routines yet." + make-one field directly visible with 3 clickable examples
    await waitFor(() => document.getElementById("routine-draft-input"), "empty state make-one input");
    const examples = document.querySelectorAll(".routine-example-chip");
    if (examples.length !== 3) {
      issues.push("expected 3 clickable examples in empty state, got " + examples.length);
    } else {
      examples[0].click();
      if (!document.getElementById("routine-draft-input").value.trim()) {
        issues.push("clicking example did not fill make-one input");
      }
    }

    // 2. 404 fallback check
    const origFetch = window.fetch.bind(window);
    window.fetch = async (url, opts) => {
      const s = typeof url === "string" ? url : (url && url.url) || "";
      if (s.includes("/api/routines/custom")) {
        return new Response(JSON.stringify({ error: "Not found" }), {
          status: 404,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (s.includes("/api/dots/eva/messages") && s.includes("thread_id=th-morning")) {
        return new Response(
          JSON.stringify({
            messages: [
              { id: 901, sender: "user", content: "List the folder and run ls -la" },
              {
                id: 902,
                sender: "assistant",
                content: "I listed the folder, and skipped the command you declined.",
                tools_used: [
                  { name: "list_dir", summary: "Listed files in /home/user/demo-repo", failed: false, duration_ms: 40 },
                  { name: "run_command", summary: "You said no to: ls -la", failed: true, duration_ms: 0 },
                ],
                notices: [
                  { kind: "approval_declined", text: "You said no to: ls -la" },
                ],
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return origFetch(url, opts);
    };

    document.getElementById("refresh-btn").click();
    await waitFor(
      () => (document.getElementById("main-content")?.textContent || "").includes("Routines need a newer Eva on this computer"),
      "404 fallback message",
    );

    // 3. Chat items 6 & 7: the step itself says "You said no to: …", once, under "Listed 1 folder, 1 step not run"
    window.location.hash = "#/";
    await waitFor(
      () => document.querySelector("#main-content h1")?.textContent.trim() === "Chat",
      "Chat view loaded",
    );
    // Select Morning check-in thread (th-morning)
    if (document.body.dataset.rail === "away") {
      document.getElementById("chat-threads-btn").click();
      await waitFor(() => document.body.dataset.rail === "over", "threads drawer");
    }
    const morningBtn = await waitFor(
      () => Array.from(document.querySelectorAll("#one-list .chat-thread-item"))
        .find((b) => (b.textContent || "").includes("Morning check-in")),
      "Morning check-in thread button",
    );
    if (!morningBtn) {
      issues.push("Morning check-in thread button not found");
    } else {
      morningBtn.click();
      await waitFor(
        () => (document.querySelector(".chat-msg.is-assistant details.chat-steps summary")?.textContent || "").includes("step not run"),
        "chat steps summary with step not run",
      );
      const msgEl = document.querySelector(".chat-msg.is-assistant");
      const summaryText = msgEl.querySelector("details.chat-steps summary").textContent.trim();
      if (summaryText !== "Listed 1 folder, 1 step not run") {
        issues.push("unexpected chat steps summary: " + summaryText);
      }
      const fullText = msgEl.textContent || "";
      const occurrences = fullText.split("You said no to: ls -la").length - 1;
      if (occurrences !== 1) {
        issues.push("expected 'You said no to: ls -la' once, found " + occurrences);
      }
      const step = [...msgEl.querySelectorAll(".chat-steps-list li")].find((li) => li.textContent.includes("You said no to: ls -la"));
      if (!step?.textContent.includes("Not run")) {
        issues.push("the refused step does not say so itself: " + step?.textContent);
      }
      if (msgEl.querySelector(".chat-msg-notices")) issues.push("a finished question left a note of its own");
    }
  } catch (err) {
    issues.push("exception: " + String(err && err.stack ? err.stack : err));
  }

  const out = document.createElement("div");
  out.id = "routines-e2e-result";
  out.hidden = true;
  out.textContent = issues.length ? "FAIL: " + issues.join(" | ") : "PASS";
  document.body.append(out);
})();
"##;

    let mut session = launch_cdp_session(browser_bin);
    for (viewport, dark) in [
        ("1280,800", false),
        ("1280,800", true),
        ("390,844", false),
        ("390,844", true),
    ] {
        let (w, h) = parse_viewport(viewport);
        let handle = preview_with_driver(PreviewScenario::Default, "/routines-e2e-driver.js", driver_js.to_string());
        let url = format!("http://{}/#/routines", handle.addr());
        let wait_res = session.open_and_wait(
            &url,
            w,
            h,
            dark,
            r#"document.getElementById("routines-e2e-result")?.textContent || """#,
            "routines-e2e-result",
            DEFAULT_STATE_WAIT_TIMEOUT,
        );
        handle.stop();
        let result_val = wait_res
            .unwrap_or_else(|err| panic!("routines E2E failed for {viewport} dark={dark}: {err}"));
        let result = result_val.as_str().unwrap_or("");
        assert_eq!(result, "PASS", "routines E2E failed for {viewport} dark={dark}: {result}");
    }
    drop(session);
}

#[test]
fn routines_polish_e2e_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping routines_polish_e2e_in_headless_browser: no headless browser installed");
        return;
    };

    let driver_js = r##"
    const isPhone = window.matchMedia("(max-width: 719px)").matches;
    const longName = "Very long routine name that checks overnight continuous integration builds, open pull requests, and release readiness across every repository in demo-repo";

    await waitForState(
      () => document.querySelector("#main-content h1")?.textContent.trim() === "Routines"
        && document.querySelector('.routine-card[data-routine-id="rt-morning"]'),
      "initial routines loaded",
    );

    // 1. Draft step: cursor focused in Name field with text selected + "Understood: ..." in normal body size/color
    document.getElementById("routines-new-btn")?.click();
    const draftInput = await waitForState(() => document.getElementById("routine-draft-input"), "draft input");
    draftInput.value = "Every 6 hours, summarize open pull requests in demo-repo";
    draftInput.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-draft-continue")?.click();
    const nameField = await waitForState(() => document.getElementById("routine-field-name"), "editor name field");
    if (nameField) {
      if (document.activeElement !== nameField) {
        issues.push("expected focus in #routine-field-name, activeElement=" + (document.activeElement?.id || document.activeElement?.tagName));
      }
      if (nameField.value.length > 0 && (nameField.selectionStart !== 0 || nameField.selectionEnd !== nameField.value.length)) {
        issues.push("expected full name selected, got " + nameField.selectionStart + ".." + nameField.selectionEnd + " of " + nameField.value.length);
      }
    }
    const understood = document.querySelector(".routine-understood");
    if (!understood) {
      issues.push("missing .routine-understood in draft step");
    } else {
      const uStyle = getComputedStyle(understood);
      const bodyStyle = getComputedStyle(document.body);
      if (uStyle.fontSize !== bodyStyle.fontSize) {
        issues.push("understood fontSize " + uStyle.fontSize + " != body " + bodyStyle.fontSize);
      }
      if (uStyle.color !== bodyStyle.color) {
        issues.push("understood color " + uStyle.color + " != body " + bodyStyle.color);
      }
    }

    // Save with a very long name to verify desktop 1-line ellipsis + controls non-wrap, and phone 2-line clamp + no overflow
    nameField.value = longName;
    nameField.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-save-btn")?.click();
    const longCard = await waitForState(
      () => Array.from(document.querySelectorAll(".routine-card"))
        .find((c) => c.querySelector(".routine-row-name")?.textContent.trim() === longName),
      "long-name routine card rendered",
    );
    if (longCard) {
      const nameEl = longCard.querySelector(".routine-row-name");
      const nameStyle = getComputedStyle(nameEl);
      if (!isPhone) {
        if (nameStyle.whiteSpace !== "nowrap" || nameStyle.textOverflow !== "ellipsis") {
          issues.push("desktop long name should be single-line ellipsis, got whiteSpace=" + nameStyle.whiteSpace + " textOverflow=" + nameStyle.textOverflow);
        }
        if (nameEl.scrollWidth <= nameEl.clientWidth) {
          issues.push("desktop long name did not truncate (" + nameEl.scrollWidth + " <= " + nameEl.clientWidth + ")");
        }
        const swRect = longCard.querySelector(".routine-switch").getBoundingClientRect();
        const btnRect = longCard.querySelector(".routine-row-controls button").getBoundingClientRect();
        const swCenterY = swRect.top + swRect.height / 2;
        const btnCenterY = btnRect.top + btnRect.height / 2;
        if (Math.abs(swCenterY - btnCenterY) > 6) {
          issues.push("desktop switch and Run now wrapped onto different rows (dy=" + Math.abs(swCenterY - btnCenterY) + ")");
        }
      } else {
        if (nameStyle.whiteSpace === "nowrap") {
          issues.push("phone long name should allow wrapping to 2 lines");
        }
        if (document.documentElement.scrollWidth > window.innerWidth + 1) {
          issues.push("phone horizontal overflow with long name: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
        }
      }
    }

    // 2. Running row ("Running…" + .mark.busy + "Stop") and clicking Stop
    const morningCard = document.querySelector('.routine-card[data-routine-id="rt-morning"]');
    const runNowBtn = Array.from(morningCard.querySelectorAll(".routine-row-controls button"))
      .find((b) => b.textContent.trim() === "Run now");
    runNowBtn?.click();
    await waitForState(
      () => {
        const c = document.querySelector('.routine-card[data-routine-id="rt-morning"]');
        const hasStop = Array.from(c.querySelectorAll(".routine-row-controls button"))
          .some((b) => b.textContent.trim() === "Stop");
        const outcomeText = c.querySelector(".routine-row-outcome")?.textContent.trim() || "";
        const hasBusy = Boolean(c.querySelector(".routine-row-outcome .mark.busy"));
        return hasStop && outcomeText === "Running…" && hasBusy;
      },
      "running row shows Running… with busy mark and Stop button",
    );
    const stopBtn = Array.from(document.querySelectorAll('.routine-card[data-routine-id="rt-morning"] .routine-row-controls button'))
      .find((b) => b.textContent.trim() === "Stop");
    stopBtn?.click();
    await waitForState(
      () => {
        const c = document.querySelector('.routine-card[data-routine-id="rt-morning"]');
        const hasRunNow = Array.from(c.querySelectorAll(".routine-row-controls button"))
          .some((b) => b.textContent.trim() === "Run now");
        const outcomeText = c.querySelector(".routine-row-outcome")?.textContent.trim() || "";
        return hasRunNow && outcomeText === "Stopped";
      },
      "Stop button restores Run now and Stopped outcome",
    );

    // 3. Failed run calm warning style (not .notice.danger), refused steps shown/absent, all-refused neutral dot, truncated "…", and "Read the whole answer"
    const origFetch = window.fetch.bind(window);
    let serveEmptyRoutines = false;
    const allRefusedRun = {
      id: "run-all-refused",
      routine_id: "rt-morning",
      started_at: "2026-12-03T09:00:00Z",
      finished_at: "2026-12-03T09:00:04Z",
      outcome: "done",
      summary: "Everything requested needed approval so nothing was changed…",
      thread_id: "th-morning",
      tools_used: [],
      refused: [
        "Did not run a shell command because routines only read.",
        "Did not edit files in demo-repo because routines only read.",
      ],
    };
    const cleanDoneRun = {
      id: "run-clean-done",
      routine_id: "rt-morning",
      started_at: "2026-12-03T08:00:00Z",
      finished_at: "2026-12-03T08:00:06Z",
      outcome: "done",
      summary: "Two runs finished cleanly overnight.",
      thread_id: "th-morning",
      tools_used: [{ name: "read_page", summary: "Read overnight runs", failed: false, duration_ms: 120 }],
      refused: [],
    };
    const signInRun = {
      ...cleanDoneRun,
      id: "run-sign-in",
      outcome: "failed",
      refused: ["Could not read mail.example.com: it asks for a sign-in. Press Sign in on this routine or its agent, and sign in there once."],
    };
    const failedRun = {
      id: "run-failed-calm",
      routine_id: "rt-morning",
      started_at: "2026-12-03T07:00:00Z",
      finished_at: "2026-12-03T07:00:09Z",
      outcome: "failed",
      summary: "Could not reach GitHub before the timeout.",
      thread_id: "",
      tools_used: [],
      refused: [],
    };

    window.fetch = async (url, opts) => {
      const s = typeof url === "string" ? url : (url && url.url) || "";
      if (serveEmptyRoutines && s.endsWith("/api/routines/custom")) {
        return new Response(JSON.stringify({ routines: [], limit: 50, timezone: "UTC" }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (!serveEmptyRoutines && s.endsWith("/api/routines/custom")) {
        const res = await origFetch(url, opts);
        const data = await res.json();
        if (Array.isArray(data.routines)) {
          for (const r of data.routines) {
            if (r.id === "rt-morning") {
              r.last_run = allRefusedRun;
            }
          }
        }
        return new Response(JSON.stringify(data), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (s.includes("/api/routines/custom/rt-morning/runs")) {
        return new Response(
          JSON.stringify({ runs: [allRefusedRun, cleanDoneRun, signInRun, failedRun] }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return origFetch(url, opts);
    };

    document.getElementById("refresh-btn")?.click();
    await waitForState(
      () => document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-outcome .mark.idle'),
      "all-refused last_run shows neutral idle dot in row",
    );
    if (document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-outcome .mark.ok')) {
      issues.push("all-refused last_run should not show green ok dot in row");
    }

    document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-toggle')?.click();
    await waitForState(
      () => document.querySelector('.routine-run-item[data-run-id="run-all-refused"]'),
      "refused and failed runs rendered",
    );

    const allRefusedEl = document.querySelector('.routine-run-item[data-run-id="run-all-refused"]');
    if (!allRefusedEl.querySelector(".routine-run-outcome .mark.idle")) {
      issues.push("all-refused run card missing neutral .mark.idle dot");
    }
    if (allRefusedEl.querySelector(".routine-run-outcome .mark.ok")) {
      issues.push("all-refused run card should not have green .mark.ok dot");
    }
    const truncSummary = allRefusedEl.querySelector(".routine-run-summary")?.textContent || "";
    if (!truncSummary.endsWith("…")) {
      issues.push("truncated summary should preserve trailing ellipsis, got: " + truncSummary);
    }
    const refusedBlock = allRefusedEl.querySelector(".routine-run-refused");
    if (!refusedBlock) {
      issues.push("missing refused block on run with refused steps");
    } else {
      const heading = refusedBlock.querySelector(".routine-run-refused-label")?.textContent.trim();
      if (heading !== "Not done because nobody was there to approve") {
        issues.push("unexpected refused heading: " + heading);
      }
      const items = refusedBlock.querySelectorAll(".routine-run-refused-list li");
      if (items.length !== 2) {
        issues.push("expected 2 refused lines, got " + items.length);
      }
    }

    const signInEl = document.querySelector('.routine-run-item[data-run-id="run-sign-in"]');
    if (signInEl?.querySelector(".routine-run-refused-label")?.textContent !== "Not done" ||
        !signInEl.querySelector('.routine-run-refused a[href^="#/agents?id="]')) {
      issues.push("a run stopped by a sign-in page must lead to that agent: " + signInEl?.textContent);
    }

    const cleanDoneEl = document.querySelector('.routine-run-item[data-run-id="run-clean-done"]');
    if (!cleanDoneEl.querySelector(".routine-run-outcome .mark.idle") || cleanDoneEl.querySelector(".routine-run-outcome .mark.ok")) {
      issues.push("a finished routine run must use neutral .mark.idle dot, never green .mark.ok");
    }
    if (cleanDoneEl.querySelector(".routine-run-outcome-text")?.textContent.trim() !== "Finished, not checked") {
      issues.push("clean done run label should be 'Finished, not checked', got: " + cleanDoneEl.querySelector(".routine-run-outcome-text")?.textContent);
    }
    if (cleanDoneEl.querySelector(".routine-run-refused")) {
      issues.push("run with no refused steps should not render refused block");
    }

    const failedEl = document.querySelector('.routine-run-item[data-run-id="run-failed-calm"]');
    const failedSummary = failedEl.querySelector(".routine-run-summary.is-failed");
    if (!failedSummary || !failedSummary.textContent.includes("Could not reach GitHub")) {
      issues.push("failed run missing calm warning summary in place");
    }
    if (failedEl.querySelector(".notice.danger")) {
      issues.push("failed run should not use a .notice.danger error banner");
    }

    // 4. "Read the whole answer" opens the thread in Chat
    const readWholeBtn = Array.from(allRefusedEl.querySelectorAll(".routine-run-actions button"))
      .find((b) => b.textContent.trim() === "Read the whole answer");
    if (!readWholeBtn) {
      issues.push("missing 'Read the whole answer' button on run with thread");
    } else {
      if ((allRefusedEl.textContent || "").includes("Open in Chat")) {
        issues.push("old 'Open in Chat' label still present");
      }
      readWholeBtn.click();
      await waitForState(
        () => document.querySelector("#main-content h1")?.textContent.trim() === "Chat"
          && (document.getElementById("main-content")?.textContent || "").includes("Two runs finished cleanly"),
        "Read the whole answer opened thread in Chat",
      );
    }

    // 5. Empty state: one sentence on what a routine is, example buttons that fill the form, and the form itself
    serveEmptyRoutines = true;
    window.location.hash = "#/routines";
    const emptyText = await waitForState(
      () => document.querySelector(".routines-empty-text"),
      "empty state description sentence",
    );
    if (!emptyText || !emptyText.textContent.trim()) {
      issues.push("missing empty state sentence on what a routine is");
    }
    if (document.getElementById("routines-new-btn") || !document.getElementById("routine-draft-input")) {
      issues.push("the empty page should show the form itself, with no second button for it");
    }
    const exampleBtns = Array.from(document.querySelectorAll(".routine-example-chip"));
    if (exampleBtns.length !== 3) {
      issues.push("expected 3 example buttons in empty state, got " + exampleBtns.length);
    } else {
      for (let i = 0; i < exampleBtns.length; i += 1) {
        exampleBtns[i].click();
        const val = document.getElementById("routine-draft-input")?.value || "";
        if (val !== exampleBtns[i].textContent) {
          issues.push("example button " + i + " did not fill form");
        }
      }
    }

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow at end: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/routines",
        "/routines-polish-e2e-driver.js",
        driver_js,
        "routines-polish-e2e-result",
        &[
            ("1280,800", false),
            ("1280,800", true),
            ("375,812", false),
            ("375,812", true),
        ],
        12000,
    );
}

#[test]
fn routines_after_run_markdown_and_refused_e2e_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping routines_after_run_markdown_and_refused_e2e_in_headless_browser: no headless browser installed");
        return;
    };

    let driver_js = r##"
    function checkNoOverflow(label) {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(
          "horizontal overflow at " + label + ": " +
          document.documentElement.scrollWidth + " > " + window.innerWidth
        );
      }
    }

    await waitForState(
      () => document.querySelector("#main-content h1")?.textContent.trim() === "Routines"
        && document.querySelector('.routine-card[data-routine-id="rt-run-failure-watch"]'),
      "routines loaded with after_run fixture",
    );

    // 1. Check consistent schedule wording in rows ("By hand" for manual, "After a Work run fails" with no next time)
    const manualCard = document.querySelector('.routine-card[data-routine-id="rt-release-notes"]');
    const manualSched = manualCard?.querySelector(".routine-row-schedule")?.textContent.trim();
    if (manualSched !== "By hand") {
      issues.push("expected manual row schedule 'By hand', got: " + manualSched);
    }
    const watchCard = document.querySelector('.routine-card[data-routine-id="rt-run-failure-watch"]');
    const watchSched = watchCard?.querySelector(".routine-row-schedule")?.textContent.trim();
    if (watchSched !== "After a Work run fails") {
      issues.push("expected after_run row schedule 'After a Work run fails', got: " + watchSched);
    }
    if (watchCard?.querySelector(".routine-row-next")) {
      issues.push("after_run routine row should not show a next run time");
    }

    // 2. Make an after_run routine using the 3rd example, check form wording & Understood line
    document.getElementById("routines-new-btn")?.click();
    await waitForState(() => document.getElementById("routine-draft-input"), "draft composer open");
    const exampleChips = Array.from(document.querySelectorAll(".routine-example-chip"));
    if (exampleChips.length !== 3) {
      issues.push("expected 3 example chips, got " + exampleChips.length);
    }
    const thirdExample = exampleChips[2];
    if (!thirdExample || thirdExample.textContent.trim() !== "When a run fails, read its report and tell me what went wrong") {
      issues.push("unexpected 3rd example text: " + (thirdExample?.textContent || ""));
    } else {
      thirdExample.click();
    }
    document.getElementById("routine-draft-continue")?.click();
    await waitForState(() => document.getElementById("routine-editor-form"), "editor form open for after_run");

    const understoodText = document.querySelector(".routine-understood")?.textContent.trim() || "";
    if (understoodText !== "Understood: After a Work run fails") {
      issues.push("unexpected Understood text: " + understoodText);
    }
    const quietCap = document.querySelector("#routine-capabilities-box .routine-capabilities-note");
    if (!quietCap?.textContent.includes("no folder of yours and cannot run commands")) {
      issues.push("missing quiet capabilities note on non-warning draft: " + (quietCap?.textContent || ""));
    }
    if (document.querySelector("#routine-capabilities-box .routine-capabilities-warning")) {
      issues.push("non-warning draft should not show capabilities warning");
    }

    const kindSelect = document.getElementById("routine-field-schedule-kind");
    const kindOptions = Array.from(kindSelect?.options || []).map((o) => o.value + ":" + o.textContent.trim());
    const expectedKindOptions = [
      "manual:Only when you start it",
      "daily:Every day at",
      "weekdays:Weekdays at",
      "weekly:Every week on",
      "weeks:Every few weeks on",
      "monthly:Every month on",
      "once:One time on",
      "every_hours:Every N hours",
      "after_routine:After another routine",
      "page_changes:When a web page changes",
      "new_files:When a file arrives, changes or is deleted in a folder",
      "after_run:After a Work run",
    ];
    if (kindOptions.join("|") !== expectedKindOptions.join("|")) {
      issues.push("unexpected schedule kind options: " + kindOptions.join("|"));
    }
    if (kindSelect?.value !== "after_run") {
      issues.push("expected schedule kind 'after_run', got: " + kindSelect?.value);
    }

    const whenSelect = document.getElementById("routine-field-schedule-when");
    const whenOptions = Array.from(whenSelect?.options || []).map((o) => o.value + ":" + o.textContent.trim());
    const expectedWhenOptions = [
      "any:Each run",
      "failed:Only when a run fails",
      "done:Only when a run succeeds",
    ];
    if (whenOptions.join("|") !== expectedWhenOptions.join("|")) {
      issues.push("unexpected schedule when options: " + whenOptions.join("|"));
    }
    if (whenSelect?.value !== "failed") {
      issues.push("expected schedule when 'failed', got: " + whenSelect?.value);
    }
    checkNoOverflow("after_run create form");

    // Save the new routine as "failed" -> row reads "After a Work run fails" with no next time
    const nameInput = document.getElementById("routine-field-name");
    nameInput.value = "After run checker";
    nameInput.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-save-btn")?.click();

    const createdCard = await waitForState(
      () => Array.from(document.querySelectorAll(".routine-card"))
        .find((c) => c.querySelector(".routine-row-name")?.textContent.trim() === "After run checker"),
      "created after_run routine card",
    );
    const createdId = createdCard?.getAttribute("data-routine-id") || "";
    if (createdCard?.querySelector(".routine-row-schedule")?.textContent.trim() !== "After a Work run fails") {
      issues.push("created after_run failed row schedule mismatch: " + createdCard?.querySelector(".routine-row-schedule")?.textContent);
    }
    if (createdCard?.querySelector(".routine-row-next")) {
      issues.push("created after_run routine should have no next run time");
    }

    // Edit the routine to "any" ("Each run") and then "done" ("Only when a run succeeds")
    for (const [nextWhen, expectedRowWords] of [
      ["any", "After each Work run"],
      ["done", "After a Work run succeeds"],
    ]) {
      const card = document.querySelector('.routine-card[data-routine-id="' + createdId + '"]');
      if (!card.querySelector(".routine-detail")) {
        card.querySelector(".routine-row-toggle")?.click();
        await waitForState(
          () => document.querySelector('.routine-card[data-routine-id="' + createdId + '"] .routine-detail'),
          "open detail for edit " + nextWhen,
        );
      }
      const editBtn = Array.from(
        document.querySelectorAll('.routine-card[data-routine-id="' + createdId + '"] .routine-detail-actions button'),
      ).find((b) => b.textContent.trim() === "Edit");
      editBtn?.click();
      const editWhen = await waitForState(
        () => document.getElementById("routine-field-schedule-when"),
        "edit when select for " + nextWhen,
      );
      editWhen.value = nextWhen;
      editWhen.dispatchEvent(new Event("change", { bubbles: true }));
      document.getElementById("routine-save-btn")?.click();
      await waitForState(
        () => document.querySelector('.routine-card[data-routine-id="' + createdId + '"] .routine-row-schedule')?.textContent.trim() === expectedRowWords,
        "row updated to " + expectedRowWords,
      );
      if (document.querySelector('.routine-card[data-routine-id="' + createdId + '"] .routine-row-next')) {
        issues.push("edited after_run (" + nextWhen + ") should have no next run time");
      }
    }

    // 3. Expand rt-run-failure-watch and verify fixture trigger line + Markdown code block
    document.querySelector('.routine-card[data-routine-id="rt-run-failure-watch"] .routine-row-toggle')?.click();
    const fixtureRunEl = await waitForState(
      () => document.querySelector('.routine-run-item[data-run-id="run-rt-401"]'),
      "fixture after_run run card rendered",
    );
    const fixtureTrigger = fixtureRunEl?.querySelector(".routine-run-trigger");
    if (!fixtureTrigger || fixtureTrigger.textContent.trim() !== "Started after run run-20261203-140000-b7c8 failed") {
      issues.push("unexpected fixture trigger line: " + (fixtureTrigger?.textContent || ""));
    }
    const fixtureTriggerLink = fixtureTrigger?.querySelector("a.routine-run-trigger-link");
    if (!fixtureTriggerLink || fixtureTriggerLink.getAttribute("href") !== "#/runs/run-20261203-140000-b7c8") {
      issues.push("unexpected fixture trigger link href: " + (fixtureTriggerLink?.getAttribute("href") || ""));
    }
    const fixtureSummary = fixtureRunEl?.querySelector(".routine-run-summary.md-body");
    if (!fixtureSummary?.querySelector(".md-pre code")?.textContent.includes("wb inspect run-20261203-140000-b7c8")) {
      issues.push("fixture run missing formatted code block");
    }
    if (!fixtureSummary?.querySelector(".md-code-inline")?.textContent.includes("migration_guard")) {
      issues.push("fixture run missing inline code");
    }
    if (!fixtureSummary?.querySelector("strong")?.textContent.includes("Clean up unused database indexes")) {
      issues.push("fixture run missing bold text");
    }
    if ((fixtureSummary?.querySelectorAll("ul.md-list li") || []).length !== 2) {
      issues.push("fixture run missing 2 list items");
    }
    checkNoOverflow("fixture after_run expanded");

    // 4. Inject runs to verify: XSS safety, long code block at 375, succeeded trigger, and 1 / 2 / 0 refused steps in row & cards
    window.xssFlag = 0;
    const oneRefusedRun = {
      id: "run-refused-1",
      routine_id: "rt-run-failure-watch",
      trigger: { kind: "run", run_id: "run-20261203-090000-e5f6", outcome: "done" },
      started_at: "2026-12-03T15:00:00Z",
      finished_at: "2026-12-03T15:00:05Z",
      outcome: "done",
      summary: "Please run:\n\n```bash\nuname -r && echo very-long-command-line-argument-without-spaces-for-mobile-overflow-check-0123456789\n```\n\nPayload check: <script>window.xssFlag=1</script> <img src=x onerror=\"window.xssFlag=2\"> [bad](javascript:window.xssFlag=3)",
      thread_id: "th-morning",
      tools_used: [{ name: "read_page", summary: "Read run report", failed: false, duration_ms: 80 }],
      refused: ["Did not run a shell command because routines only read."],
    };
    const twoRefusedRun = {
      id: "run-refused-2",
      routine_id: "rt-run-failure-watch",
      started_at: "2026-12-03T14:30:00Z",
      finished_at: "2026-12-03T14:30:04Z",
      outcome: "done",
      summary: "Checked status, two write steps were skipped.",
      thread_id: "",
      tools_used: [{ name: "list_dir", summary: "Listed demo-repo", failed: false, duration_ms: 40 }],
      refused: [
        "Did not run a shell command because routines only read.",
        "Did not edit files because routines only read.",
      ],
    };
    const zeroRefusedRun = {
      id: "run-refused-0",
      routine_id: "rt-run-failure-watch",
      trigger: { kind: "run", run_id: "run-20261203-140000-b7c8", outcome: "failed" },
      started_at: "2026-12-03T14:00:00Z",
      finished_at: "2026-12-03T14:00:03Z",
      outcome: "done",
      summary: "Everything read cleanly.",
      thread_id: "",
      tools_used: [{ name: "read_page", summary: "Read report", failed: false, duration_ms: 50 }],
      refused: [],
    };

    const origFetch = window.fetch.bind(window);
    window.fetch = async (url, opts) => {
      const s = typeof url === "string" ? url : (url && url.url) || "";
      if (s.endsWith("/api/routines/custom")) {
        const res = await origFetch(url, opts);
        const data = await res.json();
        if (Array.isArray(data.routines)) {
          for (const r of data.routines) {
            if (r.id === "rt-run-failure-watch") {
              r.last_run = oneRefusedRun;
            }
            if (r.id === "rt-morning") {
              r.last_run = zeroRefusedRun;
            }
          }
        }
        return new Response(JSON.stringify(data), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (s.includes("/api/routines/custom/rt-run-failure-watch/runs")) {
        return new Response(
          JSON.stringify({ runs: [oneRefusedRun, twoRefusedRun, zeroRefusedRun] }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return origFetch(url, opts);
    };

    document.getElementById("refresh-btn")?.click();
    await waitForState(
      () => document.querySelector('.routine-run-item[data-run-id="run-refused-1"]'),
      "injected runs rendered",
    );

    // Row with 1 refused step: "Finished, not checked · 1 step not run" + neutral .mark.idle
    const watchRowOutcome = document.querySelector('.routine-card[data-routine-id="rt-run-failure-watch"] .routine-row-outcome');
    if (watchRowOutcome?.textContent.trim() !== "Finished, not checked · 1 step not run") {
      issues.push("expected row outcome 'Finished, not checked · 1 step not run', got: " + watchRowOutcome?.textContent.trim());
    }
    if (!watchRowOutcome?.querySelector(".mark.idle") || watchRowOutcome?.querySelector(".mark.ok")) {
      issues.push("row with 1 refused step should use neutral .mark.idle, not .mark.ok");
    }

    // Row with 0 refused steps: "Finished, not checked" + neutral .mark.idle (never green .mark.ok)
    const morningRowOutcome = document.querySelector('.routine-card[data-routine-id="rt-morning"] .routine-row-outcome');
    if (morningRowOutcome?.textContent.trim() !== "Finished, not checked") {
      issues.push("expected clean row outcome 'Finished, not checked', got: " + morningRowOutcome?.textContent.trim());
    }
    if (!morningRowOutcome?.querySelector(".mark.idle") || morningRowOutcome?.querySelector(".mark.ok")) {
      issues.push("row with 0 refused steps should use neutral .mark.idle, not .mark.ok");
    }

    // Run card with 1 refused step + succeeded trigger + code block + XSS safety
    const r1 = document.querySelector('.routine-run-item[data-run-id="run-refused-1"]');
    if (r1?.querySelector(".routine-run-outcome-text")?.textContent.trim() !== "Finished, not checked · 1 step not run") {
      issues.push("run-refused-1 label mismatch: " + r1?.querySelector(".routine-run-outcome-text")?.textContent);
    }
    if (!r1?.querySelector(".routine-run-outcome .mark.idle") || r1?.querySelector(".routine-run-outcome .mark.ok")) {
      issues.push("run-refused-1 should have neutral .mark.idle");
    }
    const r1Trigger = r1?.querySelector(".routine-run-trigger");
    if (r1Trigger?.textContent.trim() !== "Started after run run-20261203-090000-e5f6 succeeded") {
      issues.push("unexpected succeeded trigger line: " + (r1Trigger?.textContent || ""));
    }
    const r1Summary = r1?.querySelector(".routine-run-summary.md-body");
    if (!r1Summary?.querySelector(".md-pre code")?.textContent.includes("uname -r")) {
      issues.push("run-refused-1 missing uname -r code block");
    }
    if (window.xssFlag !== 0) {
      issues.push("XSS payload executed in routine run summary!");
    }
    if (r1Summary?.querySelector("script, img, a[href^='javascript:']")) {
      issues.push("unsafe HTML element or javascript: link injected in routine run summary");
    }
    if (!r1Summary?.textContent.includes("<script>window.xssFlag=1</script>")) {
      issues.push("HTML-like text should appear safely as literal text");
    }

    // Run card with 2 refused steps: "Finished, not checked · 2 steps not run" + neutral .mark.idle
    const r2 = document.querySelector('.routine-run-item[data-run-id="run-refused-2"]');
    if (r2?.querySelector(".routine-run-outcome-text")?.textContent.trim() !== "Finished, not checked · 2 steps not run") {
      issues.push("run-refused-2 label mismatch: " + r2?.querySelector(".routine-run-outcome-text")?.textContent);
    }
    if (!r2?.querySelector(".routine-run-outcome .mark.idle") || r2?.querySelector(".routine-run-outcome .mark.ok")) {
      issues.push("run-refused-2 should have neutral .mark.idle");
    }

    // Run card with 0 refused steps: "Finished, not checked" + neutral .mark.idle (never green .mark.ok)
    const r0 = document.querySelector('.routine-run-item[data-run-id="run-refused-0"]');
    if (r0?.querySelector(".routine-run-outcome-text")?.textContent.trim() !== "Finished, not checked") {
      issues.push("run-refused-0 label mismatch: " + r0?.querySelector(".routine-run-outcome-text")?.textContent);
    }
    if (!r0?.querySelector(".routine-run-outcome .mark.idle") || r0?.querySelector(".routine-run-outcome .mark.ok")) {
      issues.push("run-refused-0 should have neutral .mark.idle, never .mark.ok");
    }

    checkNoOverflow("refused + markdown + long code block");

    // 4b. Capabilities warning on ~/notes draft (stands out as .notice.warn, does not block Save)
    document.getElementById("routines-new-btn")?.click();
    const notesDraft = await waitForState(() => document.getElementById("routine-draft-input"), "notes draft input");
    notesDraft.value = "Every morning at 8, tell me what is on my todo list in ~/notes";
    notesDraft.dispatchEvent(new Event("input", { bubbles: true }));
    document.getElementById("routine-draft-continue")?.click();
    const warnNotice = await waitForState(
      () => document.querySelector("#routine-capabilities-box .notice.warn.routine-capabilities-warning"),
      "capabilities warning shown for ~/notes",
    );
    if (!warnNotice?.textContent.includes("no folder of yours and cannot run commands")) {
      issues.push("unexpected capabilities warning text: " + (warnNotice?.textContent || ""));
    }
    const saveBtn = document.getElementById("routine-save-btn");
    if (!saveBtn || saveBtn.disabled) {
      issues.push("capabilities warning must not block Save");
    }
    document.querySelector('#routine-editor-form button[type="button"]:last-child')?.click();

    // 5. Clicking the trigger link opens that run in the Runs view
    const r0Live = await waitForState(
      () => document.querySelector('.routine-run-item[data-run-id="run-refused-0"]'),
      "run-refused-0 restored after cancel",
    );
    const failTriggerLink = r0Live?.querySelector("a.routine-run-trigger-link");
    if (!failTriggerLink) {
      issues.push("missing trigger link on run-refused-0");
    } else {
      failTriggerLink.click();
      await waitForState(
        () => window.location.hash === "#/runs/run-20261203-140000-b7c8"
          && (document.getElementById("main-content")?.textContent || "").includes("Clean up unused database indexes"),
        "trigger link navigated to Runs detail view",
      );
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/routines",
        "/routines-after-run-e2e-driver.js",
        driver_js,
        "routines-after-run-e2e-result",
        &[
            ("1280,800", false),
            ("1280,800", true),
            ("375,812", false),
            ("375,812", true),
        ],
        15000,
    );
}

fn http_get_bytes(addr: SocketAddr, path: &str) -> (String, String, Vec<u8>) {
    let mut stream = TcpStream::connect(addr).expect("connect to loopback preview");
    let req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).expect("write request");

    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read response bytes");
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP response should have header/body separator");
    let head = String::from_utf8_lossy(&raw[..sep]).to_string();
    let status = head.lines().next().unwrap_or("").to_string();
    (status, head, raw[sep + 4..].to_vec())
}

#[test]
fn brand_mark_inline_svg_in_sidebar_and_signin_without_letter_box() {
    let html = std::str::from_utf8(eva_web::asset("index.html").unwrap().bytes)
        .expect("index.html is UTF-8");

    // Old "E" letter box is gone.
    assert!(
        !html.contains("<span class=\"brand-mark\""),
        "old <span class=\"brand-mark\">E</span> letter box must be removed"
    );
    assert!(
        !html.contains(">E</span>"),
        "old letter E box must be removed"
    );

    // Sidebar brand mark: inline SVG beside "Eva", hidden from screen readers.
    let rail_start = html.find("<aside id=\"rail\"").expect("rail present");
    let rail_end = html[rail_start..].find("</aside>").expect("rail end") + rail_start;
    let rail = &html[rail_start..rail_end];
    assert!(
        rail.contains("<svg class=\"brand-mark\" viewBox=\"0 0 1024 1024\" aria-hidden=\"true\""),
        "sidebar must contain inline SVG .brand-mark hidden from screen readers"
    );
    assert!(
        rail.contains("d=\"M 292 512 H 732 A 220 220 0 1 0 608.4 709.7\""),
        "sidebar mark must use the exact Eva path"
    );
    assert!(
        rail.contains("stroke=\"currentColor\""),
        "sidebar mark stroke must follow currentColor"
    );
    assert!(
        rail.contains("<circle class=\"brand-mark-dot\" cx=\"700.6\" cy=\"625.3\" r=\"46\""),
        "sidebar mark must include the accent dot"
    );
    assert!(
        rail.contains("<span class=\"brand-name\">Eva</span>"),
        "sidebar mark must sit beside the word Eva"
    );

    // Sign-in card brand mark: inline SVG above "Sign in to Eva", hidden from screen readers.
    let signin_start = html
        .find("<section class=\"panel signin-card\"")
        .expect("signin card present");
    let signin_end =
        html[signin_start..].find("</section>").expect("signin card end") + signin_start;
    let signin = &html[signin_start..signin_end];
    let svg_pos = signin
        .find("<svg class=\"brand-mark brand-mark-lg\" viewBox=\"0 0 1024 1024\" aria-hidden=\"true\"")
        .expect("signin card must contain inline SVG .brand-mark-lg");
    let h1_pos = signin
        .find("<h1 id=\"signin-title\"")
        .expect("signin card must contain heading");
    assert!(
        svg_pos < h1_pos,
        "signin brand mark must appear above the heading"
    );
    assert!(
        signin.contains("d=\"M 292 512 H 732 A 220 220 0 1 0 608.4 709.7\""),
        "signin mark must use the exact Eva path"
    );
    assert!(
        signin.contains("<circle class=\"brand-mark-dot\" cx=\"700.6\" cy=\"625.3\" r=\"46\""),
        "signin mark must include the accent dot"
    );
}

#[test]
fn favicon_icons_and_manifest_served_with_valid_types_and_paths() {
    let html = std::str::from_utf8(eva_web::asset("index.html").unwrap().bytes)
        .expect("index.html is UTF-8");
    assert!(html.contains("<link rel=\"icon\" href=\"favicon.svg\" type=\"image/svg+xml\""));
    assert!(html.contains("<link rel=\"apple-touch-icon\" sizes=\"180x180\" href=\"eva-180.png\""));
    assert!(html.contains("<link rel=\"manifest\" href=\"manifest.webmanifest\""));
    assert!(html.contains("<meta name=\"theme-color\" media=\"(prefers-color-scheme: light)\" content=\"#F8F7F4\""));
    assert!(html.contains("<meta name=\"theme-color\" media=\"(prefers-color-scheme: dark)\" content=\"#141413\""));

    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // Favicon SVG
    let (status, head, body) = http_get_bytes(addr, "/favicon.svg");
    assert!(status.contains("200 OK"), "favicon status: {status}");
    assert!(
        head.to_ascii_lowercase().contains("content-type: image/svg+xml"),
        "favicon content-type: {head}"
    );
    let svg_text = std::str::from_utf8(&body).expect("favicon is UTF-8");
    assert!(svg_text.contains("<svg") && svg_text.contains("M 292 512 H 732 A 220 220 0 1 0 608.4 709.7"));

    // PNG icons
    let png_magic: &[u8] = &[0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
    for icon in ["/eva-180.png", "/eva-192.png", "/eva-512.png"] {
        let (status, head, body) = http_get_bytes(addr, icon);
        assert!(status.contains("200 OK"), "{icon} status: {status}");
        assert!(
            head.to_ascii_lowercase().contains("content-type: image/png"),
            "{icon} content-type: {head}"
        );
        assert!(
            body.starts_with(png_magic),
            "{icon} should start with PNG signature"
        );
    }

    // Web app manifest
    let (status, head, body) = http_get_bytes(addr, "/manifest.webmanifest");
    assert!(status.contains("200 OK"), "manifest status: {status}");
    assert!(
        head.to_ascii_lowercase()
            .contains("content-type: application/manifest+json"),
        "manifest content-type: {head}"
    );
    let manifest: Value = serde_json::from_slice(&body).expect("manifest parses as JSON");
    assert_eq!(manifest["name"], "Eva");
    assert_eq!(manifest["short_name"], "Eva");
    assert_eq!(manifest["display"], "standalone");
    assert_eq!(manifest["background_color"], "#141413");
    assert_eq!(manifest["theme_color"], "#141413");

    let start_url = manifest["start_url"].as_str().expect("start_url string");
    let scope = manifest["scope"].as_str().expect("scope string");
    assert!(
        start_url == "./" || start_url.starts_with("/app/"),
        "start_url must work under /app/: {start_url}"
    );
    assert!(
        scope == "./" || scope.starts_with("/app/"),
        "scope must work under /app/: {scope}"
    );

    let icons = manifest["icons"].as_array().expect("manifest icons array");
    let mut saw_192 = false;
    let mut saw_512 = false;
    let mut saw_svg_any = false;
    for icon in icons {
        let src = icon["src"].as_str().expect("icon src");
        let sizes = icon["sizes"].as_str().expect("icon sizes");
        let mime = icon["type"].as_str().expect("icon type");
        let asset = eva_web::asset(src)
            .unwrap_or_else(|| panic!("manifest references missing embedded asset: {src}"));
        assert_eq!(
            asset.content_type, mime,
            "manifest icon {src} MIME type mismatch"
        );
        if sizes == "192x192" && mime == "image/png" {
            saw_192 = true;
        }
        if sizes == "512x512" && mime == "image/png" {
            saw_512 = true;
        }
        if sizes == "any" && mime == "image/svg+xml" {
            saw_svg_any = true;
        }
    }
    assert!(saw_192, "manifest missing 192x192 PNG icon");
    assert!(saw_512, "manifest missing 512x512 PNG icon");
    assert!(saw_svg_any, "manifest missing sizes=any SVG icon");

    handle.stop();
}

#[test]
fn brand_mark_renders_with_nonzero_size_in_light_dark_and_phone_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };

    // 1. Desktop sidebar brand mark in light and dark mode.
    let sidebar_driver = r##"
    const mark = await waitForState(
      () => document.querySelector("#rail .brand svg.brand-mark"),
      "sidebar brand mark SVG",
    );
    if (mark) {
      const rect = mark.getBoundingClientRect();
      if (!(rect.width > 0 && rect.height > 0)) {
        issues.push("sidebar brand mark has zero size: " + rect.width + "x" + rect.height);
      }
      if (mark.getAttribute("aria-hidden") !== "true") {
        issues.push("sidebar brand mark missing aria-hidden=true");
      }
      const dot = mark.querySelector(".brand-mark-dot");
      const fill = dot ? getComputedStyle(dot).fill : "";
      const isDark = document.documentElement.dataset.theme === "dark";
      const expectedFill = isDark ? "rgb(90, 176, 255)" : "rgb(2, 132, 199)";
      if (fill !== expectedFill) {
        issues.push("sidebar dot fill mismatch (dark=" + isDark + "): got " + fill + ", expected " + expectedFill);
      }
    }
"##;
    run_headless_driver(
        browser_bin,
        "#/",
        "/brand-sidebar-driver.js",
        sidebar_driver,
        "brand-sidebar-result",
        &[("1280,800", false), ("1280,800", true)],
        5000,
    );

    // 2. Sign-in card brand mark at desktop and 390px phone width, in light and dark mode.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind 401 mock server");
    let addr = listener.local_addr().expect("mock addr");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_bg = stop.clone();

    let signin_driver = r##"
const issues = [];
function waitForState(fn, label, maxMs = 25000) {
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
    const timer = setTimeout(() => {
      issues.push("timeout: " + label);
      done(null);
    }, maxMs);
    check();
  });
}
(async () => {
  const mark = await waitForState(
    () => {
      const view = document.getElementById("signin-view");
      if (!view || view.hidden) return null;
      const svg = view.querySelector(".signin-card svg.brand-mark-lg");
      if (!svg) return null;
      const r = svg.getBoundingClientRect();
      return r.width > 0 && r.height > 0 ? svg : null;
    },
    "visible sign-in card brand mark",
  );
  if (mark) {
    const r = mark.getBoundingClientRect();
    if (!(r.width >= 40 && r.height >= 40)) {
      issues.push("sign-in brand mark unexpected size: " + r.width + "x" + r.height);
    }
    if (mark.getAttribute("aria-hidden") !== "true") {
      issues.push("sign-in brand mark missing aria-hidden=true");
    }
    const dot = mark.querySelector(".brand-mark-dot");
    const fill = dot ? getComputedStyle(dot).fill : "";
    const isDark = document.documentElement.dataset.theme === "dark";
    const expectedFill = isDark ? "rgb(90, 176, 255)" : "rgb(2, 132, 199)";
    if (fill !== expectedFill) {
      issues.push("sign-in dot fill mismatch (dark=" + isDark + "): got " + fill + ", expected " + expectedFill);
    }
  }
  const out = document.createElement("div");
  out.id = "brand-signin-result";
  out.hidden = true;
  out.textContent = issues.length ? "FAIL: " + issues.join(" | ") : "PASS";
  document.body.append(out);
})();
"##;

    let server_thread = thread::spawn(move || {
        while !stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                break;
            }
            let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
            let mut req_line = String::new();
            if reader.read_line(&mut req_line).is_err() {
                continue;
            }
            let target = req_line.split_whitespace().nth(1).unwrap_or("/");
            let path = target.split('?').next().unwrap_or("/");
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() || line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let (status, ctype, body): (&str, &str, Vec<u8>) = if path == "/brand-signin-driver.js"
            {
                (
                    "200 OK",
                    "application/javascript; charset=utf-8",
                    signin_driver.as_bytes().to_vec(),
                )
            } else if path.starts_with("/api/") {
                (
                    "401 Unauthorized",
                    "application/json",
                    br#"{"error":"unauthorized"}"#.to_vec(),
                )
            } else if path == "/" || path == "/index.html" {
                let html = std::str::from_utf8(eva_web::asset("index.html").unwrap().bytes)
                    .unwrap()
                    .replace(
                        "</body>",
                        "<script src=\"/brand-signin-driver.js\"></script></body>",
                    );
                ("200 OK", "text/html; charset=utf-8", html.into_bytes())
            } else if let Some(asset) = eva_web::asset(path) {
                ("200 OK", asset.content_type, asset.bytes.to_vec())
            } else {
                ("404 Not Found", "text/plain", b"not found".to_vec())
            };
            let resp = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                eva_web::CSP
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });

    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT)
        .expect("401 brand-mark mock server ready");

    let mut session = launch_cdp_session(browser_bin);
    for (viewport, dark) in [
        ("1280,800", false),
        ("1280,800", true),
        ("390,844", false),
        ("390,844", true),
    ] {
        let (w, h) = parse_viewport(viewport);
        let url = format!("http://{addr}/#/");
        let result_val = session
            .open_and_wait(
                &url,
                w,
                h,
                dark,
                r#"document.getElementById("brand-signin-result")?.textContent || """#,
                "brand-signin-result",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap_or_else(|err| {
                panic!("sign-in brand mark failed for {viewport} dark={dark}: {err}")
            });
        let result = result_val.as_str().unwrap_or("");
        assert_eq!(
            result, "PASS",
            "sign-in brand mark failed for {viewport} dark={dark}: {result}"
        );
    }
    drop(session);

    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = server_thread.join();
}

fn parse_sidebar_views(index_html: &str) -> Vec<String> {
    let nav_start = index_html
        .find(r#"<nav id="rail-nav""#)
        .expect("index.html must contain <nav id=\"rail-nav\">");
    let nav_rest = &index_html[nav_start..];
    let nav_end = nav_rest
        .find("</nav>")
        .expect("index.html rail-nav must have closing </nav>");
    let nav_html = &nav_rest[..nav_end];

    let mut views = Vec::new();
    let mut cursor = nav_html;
    while let Some(idx) = cursor.find(r#"data-route=""#) {
        let after = &cursor[idx + r#"data-route=""#.len()..];
        let end = after.find('"').expect("closing quote for data-route");
        views.push(after[..end].to_string());
        cursor = &after[end + 1..];
    }
    views
}

fn preview_endpoints_for_view(view: &str) -> Option<&'static [&'static str]> {
    match view {
        "today" => Some(&["/api/today", "/api/today/details"]),
        "first-steps" => Some(&[
            "/api/local/hardware",
            "/api/local/doctor",
            "/api/local/servers",
            "/api/local/lanes",
            "/api/local/packs",
        ]),
        "chat" => Some(&[
            "/api/overview",
            "/api/dots/eva/threads",
            "/api/dots/eva/messages?thread_id=th-morning",
            "/api/approvals?status=pending",
        ]),
        "watch-factory" => Some(&["/api/local/work-sessions", "/api/runs", "/api/local/watch"]),
        "work" => Some(&["/api/local/work-sessions", "/api/local/presets"]),
        "templates" => Some(&["/api/local/templates"]),
        "runs" => Some(&["/api/runs"]),
        "sessions" => Some(&["/api/local/sessions"]),
        "routines" => Some(&["/api/routines/custom"]),
        "factories" => Some(&["/api/local/factories"]),
        "computer" => Some(&["/api/local/hardware", "/api/local/doctor", "/api/local/servers"]),
        "models" => Some(&["/api/local/models", "/api/local/recommendation"]),
        "packs" => Some(&["/api/local/packs"]),
        "machines" => Some(&["/api/local/machines"]),
        "agents" => Some(&["/api/agents"]),
        "connections" => Some(&["/api/local/plugins", "/api/local/model-connections", "/api/local/mcp-servers"]),
        "market" => Some(&["/api/market"]),
        "library" => Some(&["/api/agents","/api/local/projects"]),
        "plugins" => Some(&["/api/local/plugins", "/api/local/kits", "/api/local/mcp-servers"]),
        "terminal" => Some(&["/api/local/terminal/presets", "/api/local/terminal/sessions"]),
        "settings" => Some(&["/api/workbench/route", "/api/local/lanes", "/api/models/order", "/api/settings/harness"]),
        _ => None,
    }
}

fn preview_json_is_non_empty(path: &str, v: &Value) -> bool {
    match path {
        "/api/today" => v["preview"] == true && v["pending"].as_u64().is_some_and(|n| n > 0),
        "/api/today/details" => v["proofs"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/overview" => v["dots"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/dots/eva/threads" => v["threads"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/dots/eva/messages?thread_id=th-morning" => {
            v["messages"].as_array().is_some_and(|a| !a.is_empty())
        }
        "/api/approvals?status=pending" => {
            v["approvals"].as_array().is_some_and(|a| !a.is_empty())
        }
        "/api/runs" => v["runs"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/routines/custom" => v["routines"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/factories" => v["factories"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/work-sessions" => {
            v["projects"].as_array().is_some_and(|a| !a.is_empty())
                && v["sessions"].as_array().is_some_and(|a| !a.is_empty())
        }
        "/api/local/presets" => v["presets"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/templates" => v["templates"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/hardware" => v.as_object().is_some_and(|o| !o.is_empty()),
        "/api/local/doctor" => v["rows"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/servers" => v["endpoints"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/models" => v["models"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/recommendation" => v.as_object().is_some_and(|o| !o.is_empty()),
        "/api/local/packs" => v["packs"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/machines" => v["machines"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/agents" => v["dots"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/market" => ["kits", "skills"].iter().all(|k| v[k].as_array().is_some_and(|a| !a.is_empty())),
        "/api/local/plugins" => v["plugins"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/kits" => v["kits"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/sessions" => v["sessions"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/mcp-servers" => v["servers"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/workbench/route" => v.as_object().is_some_and(|o| !o.is_empty()),
        "/api/local/lanes" => v["lanes"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/models/order" => v["lanes"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/settings/harness" => v["chat_engine"].is_string() && v["freehand"].is_object(),
        "/api/local/terminal/presets" => v["presets"].as_array().is_some_and(|a| !a.is_empty()),
        "/api/local/terminal/sessions" => v["sessions"].as_array().is_some_and(|a| !a.is_empty()),
        _ => match v {
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => false,
        },
    }
}

#[test]
fn sidebar_views_covered_by_preview_data_and_capture_list() {
    let html = std::str::from_utf8(
        eva_web::asset("index.html")
            .expect("embedded index.html")
            .bytes,
    )
    .expect("index.html utf-8");
    let sidebar_views = parse_sidebar_views(html);
    assert!(
        !sidebar_views.is_empty(),
        "expected at least one sidebar view in index.html"
    );

    let server = PreviewServer::bind("127.0.0.1:0").expect("bind preview server");
    let handle = server.spawn();
    let addr = handle.addr();

    for view in &sidebar_views {
        let has_capture = DOC_SHOTS.iter().any(|s| {
            s.view == Some(view.as_str())
                && !s.dark
                && s.width == DESKTOP_WIDTH
                && s.height == DESKTOP_HEIGHT
        });
        assert!(
            has_capture,
            "sidebar view `{view}` has no desktop light picture in DOC_SHOTS"
        );

        let endpoints = preview_endpoints_for_view(view).unwrap_or_else(|| {
            panic!("sidebar view `{view}` has no preview data endpoints registered")
        });
        for endpoint in endpoints {
            let (status, _head, body) = http_get(addr, endpoint);
            assert!(
                status.contains("200"),
                "sidebar view `{view}` preview endpoint `{endpoint}` returned {status}"
            );
            let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|err| {
                panic!(
                    "sidebar view `{view}` preview endpoint `{endpoint}` returned invalid JSON: {err}"
                )
            });
            assert!(
                preview_json_is_non_empty(endpoint, &parsed),
                "sidebar view `{view}` preview endpoint `{endpoint}` returned empty data: {body}"
            );
        }
    }

    handle.stop();
}

#[test]
fn preview_data_covers_required_routines_packs_and_approval() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind preview server");
    let handle = server.spawn();
    let addr = handle.addr();

    // Routines: all schedule kinds including after_run, plus runs with varied outcomes and a refused step.
    let (_status, _head, body) = http_get(addr, "/api/routines/custom");
    let routines_json: Value = serde_json::from_str(&body).expect("parse routines JSON");
    let routines = routines_json["routines"]
        .as_array()
        .expect("routines array");
    let kinds: std::collections::BTreeSet<&str> = routines
        .iter()
        .filter_map(|r| r["schedule"]["kind"].as_str())
        .collect();
    for expected in ["manual", "daily", "weekdays", "every_hours", "after_run"] {
        assert!(
            kinds.contains(expected),
            "preview routines missing schedule kind `{expected}`; found {kinds:?}"
        );
    }

    let mut outcomes = std::collections::BTreeSet::new();
    let mut has_refused = false;
    for r in routines {
        let id = r["id"].as_str().expect("routine id");
        let (_st, _hd, rbody) = http_get(addr, &format!("/api/routines/custom/{id}/runs"));
        let runs_json: Value = serde_json::from_str(&rbody).expect("parse routine runs JSON");
        for run in runs_json["runs"].as_array().expect("runs array") {
            if let Some(outcome) = run["outcome"].as_str() {
                outcomes.insert(outcome.to_string());
            }
            if run["refused"].as_array().is_some_and(|a| !a.is_empty()) {
                has_refused = true;
            }
        }
    }
    assert!(
        outcomes.len() >= 3,
        "expected varied routine run outcomes, got {outcomes:?}"
    );
    assert!(
        has_refused,
        "expected at least one routine run with a refused step"
    );

    // Packs: set up (ready), partly set up (partly_set_up), not set up (not_set_up).
    let (_status, _head, body) = http_get(addr, "/api/local/packs");
    let packs_json: Value = serde_json::from_str(&body).expect("parse packs JSON");
    let pack_states: std::collections::BTreeSet<&str> = packs_json["packs"]
        .as_array()
        .expect("packs array")
        .iter()
        .filter_map(|p| p["status"]["state"].as_str())
        .collect();
    for expected in ["ready", "partly_set_up", "not_set_up"] {
        assert!(
            pack_states.contains(expected),
            "preview packs missing state `{expected}`; found {pack_states:?}"
        );
    }

    // Chat: at least one pending approval waiting in chat.
    let (_status, _head, body) = http_get(addr, "/api/approvals?status=pending");
    let approvals_json: Value = serde_json::from_str(&body).expect("parse approvals JSON");
    let pending = approvals_json["approvals"]
        .as_array()
        .expect("approvals array");
    assert!(
        pending
            .iter()
            .any(|a| a["status"].as_str() == Some("pending")),
        "expected at least one pending approval in preview data"
    );

    handle.stop();
}

#[test]
fn doc_capture_list_has_unique_filenames_and_required_shots() {
    assert_eq!(MAX_DOC_IMAGE_BYTES, 400 * 1024);
    let mut names = std::collections::BTreeSet::new();
    for shot in DOC_SHOTS {
        assert!(
            shot.file.ends_with(".png"),
            "capture filename must end with .png: {}",
            shot.file
        );
        assert!(
            shot.route.starts_with("#/"),
            "capture route must start with #/: {}",
            shot.route
        );
        assert!(
            names.insert(shot.file),
            "duplicate capture filename in DOC_SHOTS: {}",
            shot.file
        );
    }

    assert!(DOC_SHOTS
        .iter()
        .any(|s| s.file == "chat-light.png" && !s.dark && s.verify_logo_and_no_error));
    assert!(DOC_SHOTS.iter().any(|s| s.file == "chat-dark.png" && s.dark));
    assert!(DOC_SHOTS
        .iter()
        .any(|s| s.file == "chat-phone.png" && s.width == PHONE_WIDTH && s.height == PHONE_HEIGHT));
    assert!(DOC_SHOTS
        .iter()
        .any(|s| s.file == "chat-approval.png" && !s.dark));
    assert!(DOC_SHOTS.iter().any(|s| s.file == "packs.png" && !s.dark));
    assert!(DOC_SHOTS
        .iter()
        .any(|s| s.file == "routines.png" && !s.dark && s.verify_logo_and_no_error));
    assert!(DOC_SHOTS.iter().any(|s| {
        s.file == "routines-phone.png" && s.width == PHONE_WIDTH && s.height == PHONE_HEIGHT
    }));
    assert!(DOC_SHOTS
        .iter()
        .any(|s| s.file == "signin.png" && s.require_signin && s.verify_logo_and_no_error));
}

#[test]
fn preview_scenarios_cover_first_steps_three_states() {
    // 1. Nothing set up: no lanes, no local servers, no installed agents, no ready pack.
    let s1 = PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::NothingSetUp)
        .expect("bind NothingSetUp")
        .spawn();
    let (_, _, lanes_body) = http_get(s1.addr(), "/api/local/lanes");
    let lanes: Value = serde_json::from_str(&lanes_body).expect("lanes JSON");
    assert!(lanes["lanes"].as_array().unwrap().is_empty());
    let (_, _, servers_body) = http_get(s1.addr(), "/api/local/servers");
    let servers: Value = serde_json::from_str(&servers_body).expect("servers JSON");
    assert!(servers["endpoints"].as_array().unwrap().is_empty());
    let (_, _, doctor_body) = http_get(s1.addr(), "/api/local/doctor");
    let doctor: Value = serde_json::from_str(&doctor_body).expect("doctor JSON");
    assert!(doctor["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == "agents" && r["status"] == "skip"));
    let (_, _, packs_body) = http_get(s1.addr(), "/api/local/packs");
    let packs: Value = serde_json::from_str(&packs_body).expect("packs JSON");
    assert!(packs["packs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["status"]["state"] != "ready"));
    s1.stop();

    // 2. Model found, no lane enabled and answering.
    let s2 = PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::ModelFoundNoLane)
        .expect("bind ModelFoundNoLane")
        .spawn();
    let (_, _, lanes_body) = http_get(s2.addr(), "/api/local/lanes");
    let lanes: Value = serde_json::from_str(&lanes_body).expect("lanes JSON");
    assert!(lanes["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|l| l["enabled"] == false || l["reachable"] == false));
    let (_, _, servers_body) = http_get(s2.addr(), "/api/local/servers");
    let servers: Value = serde_json::from_str(&servers_body).expect("servers JSON");
    assert!(!servers["endpoints"].as_array().unwrap().is_empty());
    let (_, _, doctor_body) = http_get(s2.addr(), "/api/local/doctor");
    let doctor: Value = serde_json::from_str(&doctor_body).expect("doctor JSON");
    assert!(doctor["rows"]
        .as_array()
        .unwrap()
        .iter()
        .any(|r| r["id"] == "google-signin" && r["status"] == "ok"));
    s2.stop();

    // 3. All done: answering lane, installed agents, ready pack.
    let s3 = PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::AllDone)
        .expect("bind AllDone")
        .spawn();
    let (_, _, lanes_body) = http_get(s3.addr(), "/api/local/lanes");
    let lanes: Value = serde_json::from_str(&lanes_body).expect("lanes JSON");
    assert!(lanes["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|l| l["enabled"] == true && l["reachable"] == true));
    let (_, _, packs_body) = http_get(s3.addr(), "/api/local/packs");
    let packs: Value = serde_json::from_str(&packs_body).expect("packs JSON");
    assert!(packs["packs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["status"]["state"] == "ready"));
    s3.stop();
}

#[test]
fn first_steps_three_states_skip_settings_and_responsive_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping first_steps headless test: no headless browser installed");
        return;
    };

    // A. Nothing set up: auto-redirect from #/ to #/first-steps, verify step states, commands,
    //    48px logo, disabled button, visible sidebar entry, no overflow at desktop & phone in light & dark,
    //    then Skip for now -> persisted across reload -> reachable again from Settings.
    let nothing_driver = r##"
    function checkNoOverflow(label) {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(label + " horizontal overflow: scrollWidth=" + document.documentElement.scrollWidth + " innerWidth=" + window.innerWidth);
      }
      for (const node of document.querySelectorAll("#main-content *")) {
        const rect = node.getBoundingClientRect();
        if (rect.width > 0 && rect.height > 0 && rect.right > window.innerWidth + 1.5) {
          issues.push(label + " element wider than viewport: " + node.tagName + "." + node.className + " right=" + Math.round(rect.right) + " vw=" + window.innerWidth);
          break;
        }
      }
    }

    if (localStorage.getItem("eva.firstSteps.skipped") !== "1") {
      const stepModel = await waitForState(
        () => {
          const view = document.querySelector('.first-steps-view[data-loaded="true"]');
          const el = document.getElementById("first-step-model");
          return view && el && el.dataset.state === "todo" ? el : null;
        },
        "auto-redirect to First steps (NothingSetUp)",
      );
      if (!stepModel) return;

      const expected = {
        computer: "done",
        model: "todo",
        agents: "todo",
        packs: "todo",
        ready: "todo",
      };
      for (const [id, want] of Object.entries(expected)) {
        const card = document.getElementById("first-step-" + id);
        if (!card || card.dataset.state !== want) {
          issues.push("NothingSetUp step " + id + " expected " + want + ", got " + (card ? card.dataset.state : "missing"));
        }
      }

      const modelText = stepModel.textContent || "";
      if (!modelText.includes("eva serve")) {
        issues.push("NothingSetUp missing eva serve command");
      }
      if (!modelText.includes("gcloud auth application-default login")) {
        issues.push("NothingSetUp missing doctor sign-in command");
      }

      const agentsText = document.getElementById("first-step-agents")?.textContent || "";
      if (!agentsText.includes("Install OMP from its vendor install page.")) {
        issues.push("NothingSetUp missing agent fix sentence");
      }

      const askBtn = document.getElementById("first-steps-ask-btn");
      if (!askBtn || !askBtn.disabled) {
        issues.push("NothingSetUp ask button should be disabled");
      }

      const navLink = document.getElementById("nav-first-steps");
      if (!navLink || navLink.hidden) {
        issues.push("NothingSetUp sidebar entry should be visible");
      }

      const logo = document.querySelector(".first-steps-hero svg.brand-mark-lg");
      if (!logo) {
        issues.push("NothingSetUp missing 48px logo mark");
      } else {
        const r = logo.getBoundingClientRect();
        if (Math.round(r.width) !== 48 || Math.round(r.height) !== 48) {
          issues.push("NothingSetUp logo mark size expected 48x48, got " + Math.round(r.width) + "x" + Math.round(r.height));
        }
      }

      checkNoOverflow("NothingSetUp");

      // Skip for now -> goes to Chat and persists in localStorage
      const skipBtn = document.getElementById("first-steps-skip");
      if (!skipBtn) {
        issues.push("missing #first-steps-skip");
        return;
      }
      skipBtn.click();
      await waitForState(() => document.getElementById("chat-input"), "chat after skip");
      if (localStorage.getItem("eva.firstSteps.skipped") !== "1") {
        issues.push("skip choice not stored in localStorage");
      }
      if (issues.length === 0) {
        window.location.reload();
        await new Promise(() => {});
      }
    } else {
      // After reload with skip remembered: stays on Chat, does not redirect back
      await waitForState(() => document.getElementById("chat-input"), "chat stays open after reload");
      if (window.location.hash === "#/first-steps") {
        issues.push("reloaded page redirected back to First steps despite skip");
      }
      // Reachable from Settings
      window.location.hash = "#/settings";
      const link = await waitForState(
        () => document.getElementById("settings-first-steps-link"),
        "First steps link in Settings",
      );
      if (link) {
        checkNoOverflow("Settings setup guide");
        link.click();
        await waitForState(() => document.getElementById("first-step-model"), "reopened First steps from Settings");
      }
    }
"##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::NothingSetUp,
        "#/",
        "/first-steps-nothing-driver.js",
        nothing_driver,
        "first-steps-nothing-result",
        &[
            ("1280,800", false),
            ("1280,800", true),
            ("390,844", false),
            ("390,844", true),
            ("320,640", false),
        ],
        7000,
    );

    // B. No native model turned on: offer OpenRouter setup or an installed chat agent.
    let model_found_driver = r##"
    const stepModel = await waitForState(
      () => {
        const view = document.querySelector('.first-steps-view[data-loaded="true"]');
        const el = document.getElementById("first-step-model");
        return view && el && el.dataset.state === "todo" ? el : null;
      },
      "First steps (ModelFoundNoLane)",
    );
    if (!stepModel) return;

    const expected = {
      computer: "done",
      model: "todo",
      agents: "done",
      packs: "todo",
      ready: "todo",
    };
    for (const [id, want] of Object.entries(expected)) {
      const card = document.getElementById("first-step-" + id);
      if (!card || card.dataset.state !== want) {
        issues.push("ModelFoundNoLane step " + id + " expected " + want + ", got " + (card ? card.dataset.state : "missing"));
      }
    }
    const modelText = stepModel.textContent || "";
    if (!modelText.includes("Ollama") || !modelText.includes("Google sign-in is working")) {
      issues.push("ModelFoundNoLane missing detected server/cloud findings: " + modelText);
    }
    if (modelText.includes("eva lanes on <name>")) {
      issues.push("ModelFoundNoLane offers an incomplete command");
    }
    const askBtn = document.getElementById("first-steps-ask-btn");
    if (!askBtn || !askBtn.disabled) {
      issues.push("ModelFoundNoLane ask button should be disabled");
    }
    const navLink = document.getElementById("nav-first-steps");
    if (!navLink || navLink.hidden) {
      issues.push("ModelFoundNoLane sidebar entry should remain visible");
    }
    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("ModelFoundNoLane horizontal overflow: " + document.documentElement.scrollWidth);
    }

    // The list of chat agents loads separately from the five setup checks.
    const omp = await waitForState(
      () => document.querySelector('[data-first-steps-engine="omp"]:enabled'),
      "installed OMP chat option",
    );
    if (document.querySelector('[data-first-steps-engine="pi"]')) {
      issues.push("Run-only Pi should not be a chat option");
    }
    const router = document.getElementById("first-steps-openrouter");
    if (!router || router.open || !router.querySelector("summary")) {
      issues.push("OpenRouter setup should start collapsed");
    } else {
      router.querySelector("summary").click();
      const command = "eva lanes add openrouter-free --service openrouter --model openrouter/free --key-from-vault";
      const code = Array.from(router.querySelectorAll(".cmd-code")).find(el => el.textContent === command);
      if (!router.open || !code?.closest(".cmd-box")?.querySelector('button[aria-label="Copy command: ' + command + '"]')) {
        issues.push("OpenRouter setup should reveal the copyable vault command");
      }
      if (!router.textContent.includes("Settings → API Keys") || !router.textContent.includes("hidden prompt") ||
          router.querySelector("input, textarea")) {
        issues.push("OpenRouter setup should explain where to create a key and keep entry in the hidden CLI prompt");
      }
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push("Expanded OpenRouter setup overflows at " + window.innerWidth);
      }
    }
    if (omp) {
      omp.click();
      await waitForState(
        () => document.querySelector('#first-steps-ask-btn:enabled') &&
          document.getElementById("first-step-model")?.textContent.includes("OMP"),
        "OMP selected and ready to ask without a native model",
      );
    }
"##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::ModelFoundNoLane,
        "#/first-steps",
        "/first-steps-model-found-driver.js",
        model_found_driver,
        "first-steps-model-found-result",
        &[("1280,800", false), ("390,844", true)],
        6000,
    );

    // C. All done: all 5 steps done, sidebar entry hidden, ask button enabled and opens Chat with starter question.
    let all_done_driver = r##"
    const stepReady = await waitForState(
      () => {
        const view = document.querySelector('.first-steps-view[data-loaded="true"]');
        const el = document.getElementById("first-step-ready");
        return view && el && el.dataset.state === "done" ? el : null;
      },
      "First steps (AllDone)",
    );
    if (!stepReady) return;

    for (const id of ["computer", "model", "agents", "packs", "ready"]) {
      const card = document.getElementById("first-step-" + id);
      if (!card || card.dataset.state !== "done") {
        issues.push("AllDone step " + id + " expected done, got " + (card ? card.dataset.state : "missing"));
      }
    }

    const navLink = document.getElementById("nav-first-steps");
    if (!navLink || !navLink.hidden) {
      issues.push("AllDone sidebar #nav-first-steps should be hidden");
    }

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("AllDone horizontal overflow: " + document.documentElement.scrollWidth);
    }

    const askBtn = document.getElementById("first-steps-ask-btn");
    if (!askBtn || askBtn.disabled) {
      issues.push("AllDone ask button should be enabled");
    } else {
      askBtn.click();
      const input = await waitForState(
        () => {
          const el = document.getElementById("chat-input");
          return el && el.value && el.value.includes("help me") ? el : null;
        },
        "chat opened with starter question",
      );
      if (!input) {
        issues.push("starter question was not pre-filled in Chat");
      }
    }
"##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::AllDone,
        "#/first-steps",
        "/first-steps-all-done-driver.js",
        all_done_driver,
        "first-steps-all-done-result",
        &[("1280,800", false), ("390,844", false)],
        6000,
    );
}

fn eva_binary_path() -> std::path::PathBuf {
    let bin_name = format!("eva{}", std::env::consts::EXE_SUFFIX);
    if let Ok(test_exe) = std::env::current_exe() {
        for dir in test_exe.ancestors().skip(1) {
            let candidate = dir.join(&bin_name);
            if candidate.is_file() {
                return candidate;
            }
            if dir.file_name().is_some_and(|n| n == "target") {
                break;
            }
        }
    }
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root");
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| workspace_root.join("target"));
    for profile in ["debug", "release"] {
        let candidate = target_dir.join(profile).join(&bin_name);
        if candidate.is_file() {
            return candidate;
        }
    }
    let out = Command::new(env!("CARGO"))
        .args([
            "build",
            "--locked",
            "-p",
            "eva-cli",
            "--bin",
            "eva",
            "--message-format=json",
        ])
        .current_dir(workspace_root)
        .output()
        .expect("run cargo build for eva binary");
    assert!(
        out.status.success(),
        "cargo build -p eva-cli --bin eva failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if v.get("reason").and_then(Value::as_str) == Some("compiler-artifact")
                && v.get("target")
                    .and_then(|t| t.get("name"))
                    .and_then(Value::as_str)
                    == Some("eva")
            {
                if let Some(exe) = v.get("executable").and_then(Value::as_str) {
                    return std::path::PathBuf::from(exe);
                }
            }
        }
    }
    panic!("cargo build -p eva-cli --bin eva succeeded but did not report an executable path");
}

fn parse_help_commands(help_output: &str) -> std::collections::BTreeSet<String> {
    let mut cmds = std::collections::BTreeSet::new();
    for line in help_output.lines() {
        if line.trim_end() == "Options:" {
            break;
        }
        // Indented command lines look like: "  lanes       List, add, ..."
        if !line.starts_with("  ") || line.starts_with("   ") {
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with('-') || trimmed.is_empty() {
            continue;
        }
        let Some(first) = trimmed.split_whitespace().next() else {
            continue;
        };
        if first
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            cmds.insert(first.to_string());
        }
    }
    cmds
}

fn parse_subcommand_help_commands(help_output: &str) -> std::collections::BTreeSet<String> {
    let mut cmds = std::collections::BTreeSet::new();
    let mut in_commands = false;
    for line in help_output.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end == "Commands:" {
            in_commands = true;
            continue;
        }
        if in_commands {
            if !line.starts_with("  ") {
                if !trimmed_end.is_empty() {
                    in_commands = false;
                }
                continue;
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with('-') || trimmed.is_empty() {
                continue;
            }
            if let Some(first) = trimmed.split_whitespace().next() {
                if first
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                {
                    cmds.insert(first.to_string());
                }
            }
        }
    }
    cmds
}

fn extract_first_steps_copy_commands(js: &str) -> Vec<String> {
    let mut commands = Vec::new();
    for line in js.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("command:") {
            let rest = rest.trim();
            if let Some(quoted) = rest.strip_prefix('"') {
                if let Some(end) = quoted.find('"') {
                    commands.push(quoted[..end].to_string());
                }
            }
        }
        if let Some(idx) = trimmed.find("commandBox(\"") {
            let after = &trimmed[idx + "commandBox(\"".len()..];
            if let Some(end) = after.find('"') {
                commands.push(after[..end].to_string());
            }
        }
    }
    commands
}

#[test]
fn first_steps_copy_commands_match_eva_help() {
    let eva_bin = eva_binary_path();
    let tmp_home = std::env::temp_dir().join(format!(
        "eva-web-help-check-{}",
        std::process::id()
    ));
    let _ = std::fs::create_dir_all(&tmp_home);

    let out = Command::new(&eva_bin)
        .arg("--help")
        .env("EVA_HOME", &tmp_home)
        .output()
        .expect("run eva --help");
    assert!(
        out.status.success(),
        "eva --help failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let help_text = String::from_utf8_lossy(&out.stdout);
    let top_commands = parse_help_commands(&help_text);
    assert!(
        !top_commands.is_empty(),
        "failed to parse top-level commands from eva --help:\n{help_text}"
    );

    let js_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/ui/view-first-steps.js");
    let js = std::fs::read_to_string(&js_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", js_path.display()));
    let offered = extract_first_steps_copy_commands(&js);
    assert!(
        !offered.is_empty(),
        "expected at least one copyable command in view-first-steps.js"
    );

    for cmd_line in &offered {
        let tokens: Vec<&str> = cmd_line.split_whitespace().collect();
        assert!(
            tokens.len() >= 2 && tokens[0] == "eva",
            "First steps copy command `{cmd_line}` must start with `eva <command>`"
        );
        let top = tokens[1];
        assert!(
            top_commands.contains(top),
            "First steps copy command `{cmd_line}` uses unknown eva command `{top}`; real commands from `eva --help`: {top_commands:?}"
        );
        if let Some(&sub) = tokens.get(2) {
            if !sub.starts_with('-') && !sub.starts_with('<') {
                let sub_out = Command::new(&eva_bin)
                    .args([top, "--help"])
                    .env("EVA_HOME", &tmp_home)
                    .output()
                    .unwrap_or_else(|e| panic!("run eva {top} --help: {e}"));
                assert!(
                    sub_out.status.success(),
                    "eva {top} --help failed: {}",
                    String::from_utf8_lossy(&sub_out.stderr)
                );
                let sub_help = String::from_utf8_lossy(&sub_out.stdout);
                let sub_commands = parse_subcommand_help_commands(&sub_help);
                assert!(
                    sub_commands.contains(sub),
                    "First steps copy command `{cmd_line}` uses unknown subcommand `{sub}` for `eva {top}`; real subcommands: {sub_commands:?}"
                );
            }
        }
    }

    let _ = std::fs::remove_dir_all(&tmp_home);
}

#[test]
fn three_levels_chat_work_build_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping three_levels_chat_work_build_in_headless_browser: no headless browser installed");
        return;
    };

    // 1. New browser with First steps unfinished -> starts on Chat level, minimal rail menu,
    //    and no visible "lane", "tier", or "harness".
    let nothing_driver = r##"
    function visibleRoutes(selector) {
      return Array.from(document.querySelectorAll(selector))
        .filter((el) => !el.hidden)
        .map((el) => el.dataset.route);
    }
    function checkNoForbiddenWords(viewName) {
      const host = document.getElementById("main-content");
      const text = host ? host.innerText || "" : "";
      const m = text.match(/\b(lanes?|tiers?|harnesses?)\b/i);
      if (m) {
        issues.push(viewName + " contains forbidden Chat-level word: " + m[0]);
      }
    }

    await waitForState(
      () => document.querySelector('.first-steps-view[data-loaded="true"]') &&
        document.querySelector("#one-list .chat-bring-btn"),
      "NothingSetUp First steps and list loaded",
    );
    if (document.documentElement.dataset.level !== "chat") {
      issues.push("NothingSetUp expected level chat, got " + document.documentElement.dataset.level);
    }
    if (localStorage.getItem("eva.level") !== null) {
      issues.push("NothingSetUp should not persist implicit level");
    }
    if (!document.getElementById("nav-new") || !document.getElementById("cmd-palette-btn")) {
      issues.push("New chat and Search buttons should be in the rail");
    }
    const chatRoutes = visibleRoutes("#rail-nav a[data-route]");
    const expectedRoutes = "first-steps,routines,connections,settings";
    if (chatRoutes.join(",") !== expectedRoutes) {
      issues.push("NothingSetUp sidebar routes expected " + expectedRoutes + ", got " + chatRoutes.join(","));
    }
    checkNoForbiddenWords("First steps");

    // Check Chat, Models, Settings at Chat level for forbidden words
    const skipBtn = document.getElementById("first-steps-skip");
    if (skipBtn) skipBtn.click();
    await waitForState(() => document.getElementById("chat-input"), "Chat loaded");
    checkNoForbiddenWords("Chat");

    window.location.hash = "#/models";
    await waitForState(() => document.getElementById("models-defaults"), "Models loaded");
    checkNoForbiddenWords("Models");

    window.location.hash = "#/settings";
    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");
    checkNoForbiddenWords("Settings");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::NothingSetUp,
        "#/",
        "/three-levels-nothing.js",
        nothing_driver,
        "three-levels-nothing-result",
        &[("1280,800", false)],
        5000,
    );

    // 2. New browser with First steps finished -> starts on Work level, First steps hidden.
    let alldone_driver = r##"
    await waitForState(
      () => document.querySelector('.first-steps-view[data-loaded="true"]') &&
        document.querySelector("#one-list .chat-thread-item"),
      "AllDone First steps and list loaded",
    );
    if (document.documentElement.dataset.level !== "work") {
      issues.push("AllDone expected default level work, got " + document.documentElement.dataset.level);
    }
    const routes = Array.from(document.querySelectorAll("#rail-nav a[data-route]"))
      .filter((el) => !el.hidden)
      .map((el) => el.dataset.route);
    if (localStorage.getItem("eva.level") !== null || localStorage.getItem("eva.level.auto") !== "work") {
      issues.push("The automatic choice must be remembered apart from the person's own choice");
    }
    const expected = "routines,agents,factories,connections,settings";
    if (routes.join(",") !== expected) {
      issues.push("AllDone sidebar routes expected " + expected + ", got " + routes.join(","));
    }
    window.location.hash = "#/models";
    await waitForState(
      () => document.getElementById("models-defaults") &&
        document.getElementById("nav-settings")?.getAttribute("aria-current") === "page",
      "models route",
    );
    window.location.hash = "#/computer";
    await waitForState(
      () => document.querySelector("#main-content h1")?.textContent.trim() === "This computer" &&
        document.getElementById("nav-settings")?.getAttribute("aria-current") === "page",
      "computer route",
    );
    window.location.hash = "#/routines";
    await waitForState(() => document.getElementById("nav-routines")?.getAttribute("aria-current") === "page", "routines route");
    window.location.hash = "#/factories";
    await waitForState(() => document.getElementById("nav-factories")?.getAttribute("aria-current") === "page", "build route");
    window.location.hash = "#/";
    await waitForState(() => document.getElementById("chat-input"), "chat route");
    // Open Work via Search
    document.getElementById("cmd-palette-btn").click();
    await waitForState(() => document.getElementById("cmd-palette")?.open, "Search opened");
    const searchInput = document.getElementById("cmd-palette-input");
    searchInput.value = "Work";
    searchInput.dispatchEvent(new Event("input", { bubbles: true }));
    await waitForState(
      () => document.getElementById("cmd-opt-view-work")?.getAttribute("aria-selected") === "true",
      "Search selected Work",
    );
    searchInput.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await waitForState(
      () => !document.getElementById("cmd-palette")?.open &&
        window.location.hash === "#/work" &&
        document.querySelector("#main-content h1")?.textContent.trim() === "Work",
      "work route via Search",
    );
    if (document.documentElement.dataset.level !== "work") issues.push("The level changed while moving between pages");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::AllDone,
        "#/first-steps",
        "/three-levels-alldone.js",
        alldone_driver,
        "three-levels-alldone-result",
        &[("1280,800", false)],
        5000,
    );

    // 3. Switching levels, exact blocks in Models & Settings, the same sidebar at every level,
    //    and persistence across reload.
    let flow_driver = r##"
    function visiblePanelTitles() {
      return Array.from(document.querySelectorAll("#main-content .panel"))
        .filter((el) => !el.hidden)
        .map((el) => (el.querySelector(".panel-title")?.textContent || "").trim());
    }
    function visibleRoutes() {
      return Array.from(document.querySelectorAll("#rail-nav a[data-route]"))
        .filter((el) => !el.hidden)
        .map((el) => el.dataset.route);
    }

    if (sessionStorage.getItem("three-levels-reloaded") !== "1") {
      await waitForState(
        () => document.getElementById("settings-level-panel") && document.querySelector("#one-list .chat-thread-item"),
        "Settings and list loaded",
      );

      // Pick Chat level
      document.querySelector('button[data-level-choice="chat"]').click();
      await waitForState(() => document.documentElement.dataset.level === "chat", "switched to chat");
      if (localStorage.getItem("eva.level") !== "chat") {
        issues.push("expected eva.level=chat in localStorage");
      }
      const chatSettingsPanels = visiblePanelTitles();
      if (!chatSettingsPanels.includes("How much to show") || !chatSettingsPanels.includes("Appearance") || !chatSettingsPanels.includes("Setup guide") || !chatSettingsPanels.includes("About")) {
        issues.push("Chat settings general panels mismatch: " + chatSettingsPanels.join("|"));
      }
      document.getElementById("settings-cat-models")?.click();
      // Default run agent and model routing order are part of Work: hidden at Chat.
      for (const id of ["settings-run-route-panel", "settings-models-order-panel"]) {
        const node = document.getElementById(id);
        if (!node || !node.hidden) issues.push(id + " should exist and be hidden at Chat level");
      }

      // Models at Chat level: one page with the defaults, the accounts and the order, no tabs
      window.location.hash = "#/models";
      await waitForState(
        () => document.getElementById("models-defaults") && document.querySelectorAll("#models-takeover .models-order-row").length > 1,
        "Models loaded at Chat",
      );
      const parts = [...document.querySelectorAll("#main-content h2")].filter((h) => h.getClientRects().length).map((h) => h.textContent.trim());
      for (const part of ["Default model", "Accounts"]) {
        if (!parts.includes(part)) issues.push("Chat models page misses " + part + ": " + parts.join("|"));
      }
      if (document.querySelector("#main-content [role=tab]") || document.getElementById("models-advanced")?.open !== false) {
        issues.push("Models should start as one page with its special settings folded away");
      }

      // The level changes page detail, never which pages there are.
      const routesAtChat = visibleRoutes().join(",");
      window.location.hash = "#/routines";
      await waitForState(() => document.querySelector(".routine-card"), "Routines opened");
      if (localStorage.getItem("eva.level") !== "chat" || document.documentElement.dataset.level !== "chat") {
        issues.push("Opening a page should not change the level");
      }
      window.location.hash = "#/settings";
      await waitForState(() => document.getElementById("settings-cat-general"), "Settings before Work");
      document.getElementById("settings-cat-general").click();
      await waitForState(() => document.querySelector('button[data-level-choice="work"]'), "level choices");
      document.querySelector('button[data-level-choice="work"]').click();
      await waitForState(() => document.documentElement.dataset.level === "work", "switched to Work");
      if (visibleRoutes().join(",") !== routesAtChat) issues.push("The sidebar must be the same at every level");

      // Models at Work level: Local Models & Engines tab shows Local model library, raw folder path hidden
      window.location.hash = "#/models?tab=local";
      await waitForState(() => visiblePanelTitles().includes("Local model library"), "Models at Work");
      const rawHintAtWork = Array.from(document.querySelectorAll('#main-content [data-level="build"]'))
        .filter((el) => !el.hidden);
      if (rawHintAtWork.length !== 0) {
        issues.push("Build-only hints should stay hidden at Work level");
      }

      // Settings at Work level: Default run agent and Models in the settings file are shown under Models & Agents category.
      window.location.hash = "#/settings";
      await waitForState(() => document.getElementById("settings-cat-models"), "Settings loaded");
      document.getElementById("settings-cat-models").click();
      await waitForState(
        () => visiblePanelTitles().includes("Default run agent") && visiblePanelTitles().includes("Models in the settings file"),
        "Work settings panels",
      );

      window.location.hash = "#/settings";
      await waitForState(() => document.getElementById("settings-cat-general"), "Settings before Build");
      document.getElementById("settings-cat-general").click();
      await waitForState(() => document.querySelector('button[data-level-choice="build"]'), "level choices");
      document.querySelector('button[data-level-choice="build"]').click();
      await waitForState(() => document.documentElement.dataset.level === "build", "switched to Build");
      document.getElementById("settings-cat-models")?.click();
      const buildSettingsPanels = visiblePanelTitles();
      if (
        !buildSettingsPanels.includes("Default run agent") ||
        !buildSettingsPanels.includes("Models in the settings file")
      ) {
        issues.push("Build settings panels missing the Work blocks: " + buildSettingsPanels.join("|"));
      }

      // Reload and verify Build level persists
      if (issues.length === 0) {
        sessionStorage.setItem("three-levels-reloaded", "1");
        window.location.reload();
        await new Promise(() => {});
      }
    } else {
      await waitForState(
        () => document.getElementById("settings-level-panel") && document.querySelector("#one-list .chat-thread-item"),
        "Settings and list after reload",
      );
      if (document.documentElement.dataset.level !== "build" || localStorage.getItem("eva.level") !== "build") {
        issues.push("Build level did not survive reload: dataset=" + document.documentElement.dataset.level);
      }
      const buildRoutes = visibleRoutes();
      if (!buildRoutes.includes("routines") || !buildRoutes.includes("factories")) {
        issues.push("Build sidebar missing used routes after reload: " + buildRoutes.join(","));
      }
      if (!document.querySelector('#settings-pages-panel a[href="#/computer"]')) {
        issues.push("Settings Pages panel missing This computer link after reload");
      }
      window.location.hash = "#/models";
      await waitForState(() => document.querySelector('.models-accounts a[href="#/models?tab=local"]'), "Models at Build after reload");
      document.querySelector('.models-accounts a[href="#/models?tab=local"]')?.click();
      await waitForState(() => document.querySelector(".models-library-hint"), "Models local folder hint at Build");
      const visibleBuildHints = Array.from(document.querySelectorAll('#main-content [data-level="build"]'))
        .filter((el) => !el.hidden);
      if (visibleBuildHints.length === 0) {
        issues.push("Models raw local folder hint should be visible at Build level");
      }
    }
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/three-levels-flow.js",
        flow_driver,
        "three-levels-flow-result",
        &[("1280,800", false)],
        8000,
    );

    // 4. Phone width (390x844, light and dark): rail drawer opens from header button, same menu at
    //    Chat and Work levels, no horizontal overflow.
    let phone_driver = r##"
    function visibleDrawerRoutes() {
      return Array.from(document.querySelectorAll("#rail-nav a[data-route]"))
        .filter((el) => !el.hidden)
        .map((el) => el.dataset.route);
    }
    function checkOverflow(label) {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(label + " horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
      }
    }

    await waitForState(
      () => document.getElementById("settings-level-panel") && document.querySelector("#one-list .chat-thread-item"),
      "Phone Settings and list loaded",
    );
    if (document.body.dataset.rail !== "away" || document.getElementById("chat-threads-btn")?.hidden) {
      issues.push("Phone should start with rail away and #chat-threads-btn visible");
    }

    // Chat level on phone
    document.querySelector('button[data-level-choice="chat"]').click();
    await waitForState(() => document.documentElement.dataset.level === "chat", "Phone Chat level");
    checkOverflow("phone-chat");
    document.getElementById("chat-threads-btn").click();
    await waitForState(() => document.body.dataset.rail === "over", "Phone Chat drawer open");
    const chatDrawerRoutes = visibleDrawerRoutes();
    if (chatDrawerRoutes.join(",") !== "routines,agents,factories,connections,settings") {
      issues.push("Phone Chat drawer routes mismatch: " + chatDrawerRoutes.join(","));
    }
    checkOverflow("phone-chat-drawer");
    document.getElementById("rail-collapse-btn").click();
    await waitForState(() => document.body.dataset.rail === "away", "Phone Chat drawer closed");

    // Work level on phone
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Phone Work level");
    checkOverflow("phone-work");
    document.getElementById("chat-threads-btn").click();
    await waitForState(() => document.body.dataset.rail === "over", "Phone Work drawer open");
    const workDrawerRoutes = visibleDrawerRoutes();
    if (workDrawerRoutes.join(",") !== chatDrawerRoutes.join(",")) {
      issues.push("Phone drawer menu changed with level: " + workDrawerRoutes.join(","));
    }
    checkOverflow("phone-work-drawer");
    document.getElementById("rail-collapse-btn").click();
    await waitForState(() => document.body.dataset.rail === "away", "Phone Work drawer closed");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/three-levels-phone.js",
        phone_driver,
        "three-levels-phone-result",
        &[("390,844", false), ("390,844", true)],
        6000,
    );
}

#[test]
fn factory_folder_suggestions_ignore_late_reads_and_offer_declared_checks() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping factory folder suggestion test, no headless browser found");
        return;
    };
    let driver = r##"
    const field = name => document.getElementById("factory-wizard-" + name);
    const click = name => field(name).click();
    function selectFolder(path) {
      const input = field("folder");
      input.value = path;
      input.dispatchEvent(new Event("input", { bubbles: true }));
    }
    const originalFetch = window.fetch;
    const respond = data => new Response(JSON.stringify(data), { headers: { "content-type": "application/json" } });
    let deferred;
    let planReady = false;
    window.fetch = (path, options) => {
      if (path === "/api/local/factories/plan" && planReady) {
        return Promise.resolve(respond({
          suggested_checks: ["npm test"], optional_checks: ["npm run test:browser"],
          check_evidence: ["package.json", "package-lock.json"], model_called: false,
        }));
      }
      if (String(path).startsWith("/api/local/look?") || path === "/api/local/factories/plan" ||
          path === "/api/local/factories/prepare") {
        return new Promise(resolve => { deferred = resolve; });
      }
      return originalFetch(path, options);
    };
    async function release(data) {
      deferred(respond(data));
      deferred = null;
      await new Promise(resolve => setTimeout(resolve, 0));
    }
    await waitForState(() => document.getElementById("factory-empty-create"), "Empty factory list");
    document.getElementById("factory-empty-create").click();
    selectFolder("/home/user/old");
    click("look-btn");
    selectFolder("/home/user/model");
    await release({ folder: "/home/user/old", proposed_check: { commands: ["stale"] } });
    if (field("folder").value !== "/home/user/model" || document.getElementById("factory-look-findings")) {
      issues.push("Late look replaced the current folder");
    }
    click("next-purpose");
    click("plan-btn");
    click("back-folder");
    click("next-purpose");
    await release({ suggested_checks: ["stale"] });
    if (document.getElementById("factory-blueprint-card") || field("plan-btn").disabled) {
      issues.push("Late plan revived after going back");
    }
    planReady = true;
    click("plan-btn");
    const card = await waitForState(() => document.getElementById("factory-blueprint-card"), "Folder check choices");
    if (!card.innerText.includes("package.json") || !field("purpose-form").innerText.includes("no model is called")) {
      issues.push("Folder evidence or local planning explanation missing");
    }
    card.querySelector("button").click();
    click("next-exec");
    if (field("check").value !== "npm test && npm run test:browser") issues.push("Optional check missing");
    click("back-purpose");
    document.querySelector("#factory-blueprint-card button").click();
    click("next-exec");
    if (field("check").value !== "npm test") issues.push("Optional check remained after removal");
    click("prepare-btn");
    click("back-purpose");
    await release({ checks_to_run: ["stale"] });
    if (!field("purpose") || document.getElementById("factory-prepare-review")) {
      issues.push("Late preparation advanced to review");
    }
    window.fetch = originalFetch;
"##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::NothingSetUp,
        "#/factories",
        "/factory-folder-suggestions.js",
        driver,
        "factory-folder-suggestions-result",
        &[("1280,800", false), ("320,667", true)],
        8000,
    );
}

#[test]
fn factories_wizard_node_view_and_levels_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless factories test: no chromium/chrome binary in PATH");
        return;
    };

    let main_driver = r##"
    function setInputValue(el, val) {
      el.value = val;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }

    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");

    // Build remains reachable in the rail at every level once factories exist.
    document.querySelector('button[data-level-choice="chat"]').click();
    await waitForState(
      () => document.documentElement.dataset.level === "chat" && !document.getElementById("nav-factories")?.hidden,
      "switched to chat with Build visible in rail",
    );
    const navFactories = document.getElementById("nav-factories");

    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "switched to work");
    if (navFactories.hidden) {
      issues.push("Build (Factories) nav item must remain visible at All options level");
    }

    window.location.hash = "#/factories";
    await waitForState(
      () => document.querySelector('#factories-list [data-factory-name="demo-app"]'),
      "Factories list loaded",
    );

    // Plain vocabulary check (no lane/tier/harness in user-facing copy).
    const visibleText = (document.getElementById("main-content").innerText || "").toLowerCase();
    for (const bad of ["lane", "tier", "harness"]) {
      if (new RegExp("\\b" + bad + "\\b", "i").test(visibleText)) {
        issues.push("Factories view contains forbidden word: " + bad);
      }
    }

    // Autonomous level option must NOT be shown at Work level.
    document.querySelector('[data-action="change-level"][data-factory="demo-app"]').click();
    await waitForState(
      () => document.querySelector('[data-level-panel="demo-app"]'),
      "demo-app level panel open at Work",
    );
    if (document.querySelector('[data-level-option="autonomous"]')) {
      issues.push("Autonomous level option must not be shown at Work UI level");
    }

    // 2. Guided 4-step studio: Step 1 (folder & look), Step 2 (purpose & planner), Step 3 (execution & proof), Step 4 (confirm).
    document.getElementById("factory-create-open").click();
    await waitForState(() => document.getElementById("factory-wizard-folder"), "Wizard Step 1 open");

    setInputValue(document.getElementById("factory-wizard-folder"), "/home/user/new-service");
    document.getElementById("factory-wizard-look-btn").click();
    await waitForState(() => document.getElementById("factory-look-findings"), "Look findings rendered");

    const lookText = document.getElementById("factory-look-findings").innerText || "";
    if (!lookText.includes("Rust") || !lookText.includes("AGENTS.md") || !lookText.includes("cargo test")) {
      issues.push("Look findings missing expected details: " + lookText);
    }
    document.getElementById("factory-wizard-next-purpose").click();
    await waitForState(() => document.getElementById("factory-wizard-purpose"), "Wizard Step 2 open");
    setInputValue(document.getElementById("factory-wizard-purpose"), "Keep unit tests green");
    document.getElementById("factory-wizard-next-exec").click();
    await waitForState(() => document.getElementById("factory-wizard-prepare-form"), "Wizard Step 3 open");
    if (document.getElementById("factory-wizard-level").value !== "guarded") {
      issues.push("Wizard level must default to guarded");
    }

    document.getElementById("factory-wizard-prepare-btn").click();
    await waitForState(() => document.getElementById("factory-prepare-review"), "Prepare review rendered");
    const confirmBtn = document.getElementById("factory-wizard-confirm-btn");
    if (!confirmBtn || !confirmBtn.disabled) {
      issues.push("Confirm button must be disabled until folder trust is checked");
    }
    const trustBox = document.getElementById("factory-wizard-trust");
    trustBox.checked = true;
    trustBox.dispatchEvent(new Event("change", { bubbles: true }));
    await waitForState(
      () => !document.getElementById("factory-wizard-confirm-btn").disabled,
      "Confirm button enabled after trust check",
    );
    document.getElementById("factory-wizard-confirm-btn").click();

    await waitForState(
      () =>
        document.querySelector('#factories-list [data-factory-name="new-service"]') &&
        document.getElementById("factory-graph-svg"),
      "Created factory displayed and node view opened",
    );

    // 3. Node view: SVG nodes & edges, zoom controls, node guidance card + enforcement note.
    const svg = document.getElementById("factory-graph-svg");
    const nodeIds = Array.from(svg.querySelectorAll(".factory-node")).map((n) => n.dataset.nodeId);
    for (const expectedId of ["intake", "plan", "approval", "build", "check", "repair", "guard", "deliver", "notice"]) {
      if (!nodeIds.includes(expectedId)) {
        issues.push("SVG graph missing expected node: " + expectedId);
      }
    }
    const edgeCount = svg.querySelectorAll("path.factory-edge").length;
    if (edgeCount < 8) {
      issues.push("SVG graph expected at least 8 edges, got " + edgeCount);
    }

    const vbBefore = svg.getAttribute("viewBox");
    if (document.getElementById("factory-zoom-level").textContent.trim() !== "100%") {
      issues.push("Initial zoom readout expected 100%");
    }
    document.getElementById("factory-zoom-in").click();
    await waitForState(
      () => document.getElementById("factory-zoom-level").textContent.trim() === "120%",
      "Zoom in updated to 120%",
    );
    const vbZoomedIn = document.getElementById("factory-graph-svg").getAttribute("viewBox");
    if (vbZoomedIn === vbBefore) {
      issues.push("Zoom in did not update SVG viewBox");
    }
    document.getElementById("factory-zoom-out").click();
    await waitForState(
      () => document.getElementById("factory-zoom-level").textContent.trim() === "100%",
      "Zoom out returned to 100%",
    );
    document.getElementById("factory-zoom-out").click();
    await waitForState(
      () => document.getElementById("factory-zoom-level").textContent.trim() === "80%",
      "Zoom out updated to 80%",
    );
    document.getElementById("factory-zoom-reset").click();
    await waitForState(
      () => document.getElementById("factory-zoom-level").textContent.trim() === "100%",
      "Zoom reset returned to 100%",
    );

    document.querySelector('#factory-graph-svg [data-node-id="guard"]').dispatchEvent(
      new MouseEvent("click", { bubbles: true }),
    );
    await waitForState(
      () => (document.getElementById("factory-node-detail").innerText || "").toLowerCase().includes("what can go wrong"),
      "Guard node guidance card shown",
    );
    const detailText = (document.getElementById("factory-node-detail").innerText || "").toLowerCase();
    if (
      !detailText.includes("guard") ||
      !detailText.includes("what it does") ||
      !detailText.includes("why it is there") ||
      !detailText.includes("what can go wrong") ||
      !detailText.includes("not enforced")
    ) {
      issues.push("Node detail card missing guidance or enforcement note: " + detailText);
    }

    // 4. Autonomous level control requires Build UI level, the Turbo safety level, and explicit confirmation.
    //    The preview stands in for `eva level turbo` at the computer; the browser itself can not raise it.
    await fetch("/api/preview/work-level", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ level: "turbo" }),
    });
    window.location.hash = "#/settings";
    await waitForState(() => document.getElementById("settings-level-panel"), "Back on Settings");
    document.querySelector('button[data-level-choice="build"]').click();
    await waitForState(() => document.documentElement.dataset.level === "build", "Switched to Build");
    if (navFactories.hidden) {
      issues.push("Factories nav item must be visible at Build level");
    }

    window.location.hash = "#/factories";
    await waitForState(
      () => document.querySelector('#factories-list [data-factory-name="new-service"]'),
      "Back on Factories at Build level",
    );
    document.querySelector('[data-action="change-level"][data-factory="new-service"]').click();
    // The option is drawn switched off until the page has re-read the computer's level.
    await waitForState(
      () => {
        const option = document.querySelector('[data-level-option="autonomous"]');
        return option && !option.disabled;
      },
      "Autonomous option visible and switched on at Build level with Turbo",
    );
    document.querySelector('[data-level-option="autonomous"]').click();
    await waitForState(
      () => document.getElementById("factory-autonomous-review-btn"),
      "Autonomous review button shown",
    );
    document.getElementById("factory-autonomous-review-btn").click();
    await waitForState(
      () => document.getElementById("factory-autonomous-confirm-dialog"),
      "Autonomous confirmation dialog shown",
    );
    const confirmText = document.getElementById("factory-autonomous-confirm-dialog").innerText || "";
    if (!confirmText.includes("/home/user/new-service") || !confirmText.includes("20 minutes per run")) {
      issues.push("Autonomous confirmation dialog missing folder or limits: " + confirmText);
    }
    if (!document.getElementById("factory-autonomous-submit-btn").disabled) {
      issues.push("Autonomous confirm submit button must start disabled");
    }
    setInputValue(document.getElementById("factory-autonomous-confirm-input"), "new-service");
    await waitForState(
      () => !document.getElementById("factory-autonomous-submit-btn").disabled,
      "Autonomous submit enabled after typing factory name",
    );
    document.getElementById("factory-autonomous-submit-btn").click();
    await waitForState(
      () =>
        (document.querySelector('#factories-list [data-factory-name="new-service"]').innerText || "").includes(
          "Autonomous",
        ),
      "Factory level updated to Autonomous",
    );
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/factories-main.js",
        main_driver,
        "factories-main-result",
        &[("1280,800", false)],
        12000,
    );

    // 5. Empty state + graceful 404 error handling on NothingSetUp scenario.
    let empty_driver = r##"
    function setInputValue(el, val) {
      el.value = val;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }

    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Work level");

    window.location.hash = "#/factories";
    await waitForState(() => document.getElementById("factories-empty-state"), "Empty state shown");
    const emptyText = document.getElementById("factories-empty-state").innerText || "";
    if (!emptyText.includes("code factory") || !document.getElementById("factory-empty-create")) {
      issues.push("Empty state missing explanation or create button: " + emptyText);
    }

    document.getElementById("factory-empty-create").click();
    await waitForState(() => document.getElementById("factory-wizard-folder"), "Wizard opened from empty state");
    setInputValue(document.getElementById("factory-wizard-folder"), "/home/user/missing-folder");
    document.getElementById("factory-wizard-look-btn").click();
    await waitForState(
      () => (document.getElementById("factory-wizard").innerText || "").includes("does not exist"),
      "Graceful 404 error displayed for missing folder",
    );
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::NothingSetUp,
        "#/settings",
        "/factories-empty.js",
        empty_driver,
        "factories-empty-result",
        &[("1280,800", false)],
        8000,
    );
}

#[test]
fn preview_templates_list_detail_and_render() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("start preview server");
    let handle = server.spawn();
    let addr = handle.addr();

    let (status, _hdrs, body) = http_get(addr, "/api/local/templates");
    assert!(status.contains("200 OK"), "status was {status}");
    let list: Value = serde_json::from_str(&body).expect("templates json");
    let templates = list["templates"].as_array().expect("templates array");
    assert!(
        templates.iter().any(|t| t["kind"] == "chat")
            && templates.iter().any(|t| t["kind"] == "work")
            && templates.iter().any(|t| t["kind"] == "factory"),
        "expected chat, work, and factory templates"
    );

    let (status, _hdrs, body) = http_get(addr, "/api/local/templates?level=chat&kind=chat");
    assert!(status.contains("200 OK"), "status was {status}");
    let filtered: Value = serde_json::from_str(&body).expect("filtered json");
    let items = filtered["templates"].as_array().expect("filtered array");
    assert!(!items.is_empty());
    assert!(items.iter().all(|t| t["level"] == "chat" && t["kind"] == "chat"));

    let (status, _hdrs, _body) = http_get(addr, "/api/local/templates?level=invalid");
    assert!(status.contains("400 Bad Request"), "status was {status}");

    let (status, _hdrs, body) = http_get(addr, "/api/local/templates/explain-topic");
    assert!(status.contains("200 OK"), "status was {status}");
    let detail: Value = serde_json::from_str(&body).expect("detail json");
    assert_eq!(detail["id"], "explain-topic");
    assert!(detail["prompt"].as_str().unwrap_or("").contains("{topic}"));

    let (status, _hdrs, _body) = http_get(addr, "/api/local/templates/does-not-exist");
    assert!(status.contains("404 Not Found"), "status was {status}");

    let (status, _hdrs, body) = http_post(
        addr,
        "/api/local/templates/explain-topic/render",
        r#"{"values":{}}"#,
    );
    assert!(status.contains("400 Bad Request"), "status was {status}");
    let err: Value = serde_json::from_str(&body).expect("missing_inputs json");
    assert_eq!(err["code"], "missing_inputs");
    assert_eq!(err["missing_inputs"], serde_json::json!(["topic"]));

    let (status, _hdrs, body) = http_post(
        addr,
        "/api/local/templates/explain-topic/render",
        r#"{"values":{"topic":"demo-repo caching"}}"#,
    );
    assert!(status.contains("200 OK"), "status was {status}");
    let rendered: Value = serde_json::from_str(&body).expect("rendered json");
    assert_eq!(
        rendered["rendered"],
        "Explain demo-repo caching in plain words with one small example."
    );
}

#[test]
fn templates_gallery_and_settings_map_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping templates_gallery_and_settings_map_in_headless_browser: no headless browser installed");
        return;
    };

    let driver = r##"
    function setInputValue(el, val) {
      el.value = val;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }
    function visibleMapGroups() {
      return Array.from(document.querySelectorAll("#settings-map [data-settings-map-group]"))
        .filter((el) => !el.hidden)
        .map((el) => el.dataset.settingsMapGroup);
    }
    function visibleMapItems() {
      return Array.from(document.querySelectorAll("#settings-map [data-settings-map-group]"))
        .filter((el) => !el.hidden)
        .flatMap((g) =>
          Array.from(g.querySelectorAll("[data-settings-map-item]")).map((el) => el.dataset.settingsMapItem),
        );
    }

    // 1. Start at Settings, switch to Chat level, verify Settings Map Chat sections.
    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");
    document.querySelector('button[data-level-choice="chat"]').click();
    await waitForState(() => document.documentElement.dataset.level === "chat", "Chat level active");

    if (visibleMapGroups().join(",") !== "chat") {
      issues.push("Chat Settings Map groups mismatch: " + visibleMapGroups().join(","));
    }
    const chatItems = visibleMapItems().join(",");
    if (chatItems !== "general,agents,usage,apps,models,chat-defaults,plugins,memory,safety,privacy,connection,messaging,phone,templates,system,health-checks,updates") {
      issues.push("Chat Settings Map items mismatch: " + chatItems);
    }

    // Verify Templates is reachable from Settings even at Chat level, and open it.
    const templatesLink = document.getElementById("settings-templates-link");
    if (!templatesLink || templatesLink.hidden) {
      issues.push("#settings-templates-link should be visible at Chat level");
    }
    templatesLink.click();
    await waitForState(
      () => document.querySelector('.templates-view[data-loaded="true"]'),
      "Templates loaded at Chat level",
    );

    // At Chat level: Chat starters section visible, quiet Show more note visible, no forbidden words.
    const chatSections = Array.from(document.querySelectorAll("[data-templates-section]"))
      .map((el) => el.dataset.templatesSection);
    if (chatSections.join(",") !== "chat") {
      issues.push("Chat level expected only chat templates section, got " + chatSections.join(","));
    }
    if (!document.getElementById("templates-show-more-note")) {
      issues.push("Expected quiet Show more note at Chat level when Work/Build templates are hidden");
    }
    const chatTemplatesText = (document.getElementById("main-content").innerText || "");
    const forbidden = chatTemplatesText.match(/\b(lanes?|tiers?|harnesses?)\b/i);
    if (forbidden) {
      issues.push("Templates view contains forbidden word: " + forbidden[0]);
    }

    // 2. Open a Chat starter template, fill input, submit -> POST /api/local/templates/{id}/render.
    const explainCard = document.querySelector('[data-template-id="explain-topic"]');
    if (!explainCard) {
      issues.push("Missing explain-topic template card");
    } else {
      explainCard.click();
      await waitForState(() => document.getElementById("template-render-form"), "Template detail opened");
      const topicInput = document.querySelector('[data-template-input="topic"]');
      if (!topicInput) {
        issues.push("Missing topic input field");
      } else {
        setInputValue(topicInput, "demo-repo build caching");
        document.getElementById("template-render-btn").click();
        await waitForState(
          () => document.getElementById("template-rendered-text"),
          "Rendered prompt displayed",
        );
        const renderedText = (document.getElementById("template-rendered-text").textContent || "").trim();
        if (!renderedText.includes("demo-repo build caching")) {
          issues.push("Rendered prompt did not substitute input: " + renderedText);
        }

        // 3. Click "Send to Chat" -> navigates to #/chat and pre-fills #chat-input.
        document.getElementById("template-send-chat-btn").click();
        await waitForState(
          () => document.getElementById("chat-input") && document.getElementById("chat-input").value.includes("demo-repo build caching"),
          "Send to Chat navigated and pre-filled composer",
        );
      }
    }

    // 4. Switch to Work level, check Settings Map Work additions, then verify grouped Templates sections.
    window.location.hash = "#/settings";
    await waitForState(() => document.getElementById("settings-level-panel"), "Settings for Work");
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Work level active");

    if (visibleMapGroups().join(",") !== "chat,work") {
      issues.push("Work Settings Map groups mismatch: " + visibleMapGroups().join(","));
    }
    const workItems = visibleMapItems().join(",");
    if (workItems !== "general,agents,usage,apps,models,chat-defaults,plugins,memory,safety,privacy,connection,messaging,phone,templates,system,health-checks,updates,packs,routines,factories,machines,model-order,run-route") {
      issues.push("Work Settings Map items mismatch: " + workItems);
    }

    window.location.hash = "#/templates";
    await waitForState(
      () => document.querySelectorAll("[data-templates-section]").length === 3,
      "All three template sections visible at Work",
    );
    const workSections = Array.from(document.querySelectorAll("[data-templates-section]"))
      .map((el) => el.dataset.templatesSection);
    if (workSections.join(",") !== "chat,work,factory") {
      issues.push("Work level template sections mismatch: " + workSections.join(","));
    }

    // Check unready template shows missing needs guidance, and factory template offers Open in Factories.
    const unreadyCard = document.querySelector('[data-template-id="inbox-triage"]');
    if (unreadyCard) {
      unreadyCard.click();
      await waitForState(() => document.getElementById("template-missing-needs"), "Missing needs shown");
    } else {
      issues.push("Missing inbox-triage card at Work level");
    }

    const factoryCard = document.querySelector('[data-template-id="fix-failing-test"]');
    if (factoryCard) {
      factoryCard.click();
      await waitForState(() => document.querySelector('[data-template-input="test_name"]'), "Factory template opened");
      setInputValue(document.querySelector('[data-template-input="test_name"]'), "smoke_test");
      document.getElementById("template-render-btn").click();
      await waitForState(() => document.getElementById("template-open-factories-btn"), "Open in Factories shown");
    } else {
      issues.push("Missing fix-failing-test factory card at Work level");
    }

    // 5. Switch to Build level and verify Build Settings Map additions.
    window.location.hash = "#/settings";
    await waitForState(() => document.getElementById("settings-level-panel"), "Settings for Build");
    document.querySelector('button[data-level-choice="build"]').click();
    await waitForState(() => document.documentElement.dataset.level === "build", "Build level active");

    // The model order and who does the work moved to Work; Build adds no Settings cards of its own.
    if (visibleMapGroups().join(",") !== "chat,work") {
      issues.push("Build Settings Map groups mismatch: " + visibleMapGroups().join(","));
    }
    const buildItems = visibleMapItems().join(",");
    if (
      buildItems !==
      "general,agents,usage,apps,models,chat-defaults,plugins,memory,safety,privacy,connection,messaging,phone,templates,system,health-checks,updates,packs,routines,factories,machines,model-order,run-route"
    ) {
      issues.push("Build Settings Map items mismatch: " + buildItems);
    }
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/templates-and-settings-map.js",
        driver,
        "templates-and-settings-map-result",
        &[("1280,800", false)],
        12000,
    );
}

#[test]
fn preview_serves_sessions_detail_end_resume_and_custom_mcp_servers() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind preview server");
    let handle = server.spawn();
    let addr = handle.addr();

    // GET /api/local/sessions with omitted folder defaults to /home/user/demo-repo
    let (status, _, body) = http_get(addr, "/api/local/sessions");
    assert!(status.contains("200"), "expected 200, got {status}: {body}");
    let list: Value = serde_json::from_str(&body).expect("valid sessions JSON");
    assert_eq!(list["folder"], "/home/user/demo-repo");
    let sessions = list["sessions"].as_array().expect("sessions array");
    assert!(!sessions.is_empty());
    let first_id = sessions[0]["id"].as_str().expect("first session id").to_string();
    assert_eq!(sessions[0]["ended"], false);

    // GET /api/local/sessions/{id} returns turns
    let (status, _, body) = http_get(addr, &format!("/api/local/sessions/{first_id}"));
    assert!(status.contains("200"), "expected 200, got {status}: {body}");
    let detail: Value = serde_json::from_str(&body).expect("valid session detail JSON");
    assert_eq!(detail["id"], first_id);
    assert!(detail["turns"].as_array().is_some_and(|t| t.len() >= 2));

    // POST /api/local/sessions/{id}/end marks ended: true
    let (status, _, body) = http_post(addr, &format!("/api/local/sessions/{first_id}/end"), "{}");
    assert!(status.contains("200"), "expected 200, got {status}: {body}");
    let ended: Value = serde_json::from_str(&body).expect("valid end JSON");
    assert_eq!(ended["ended"], true);

    let (_, _, body) = http_get(addr, "/api/local/sessions");
    let list_after_end: Value = serde_json::from_str(&body).expect("valid sessions JSON");
    assert_eq!(list_after_end["sessions"][0]["ended"], true);

    // POST /api/local/sessions/{id}/resume returns safe command and clears ended
    let (status, _, body) = http_post(addr, &format!("/api/local/sessions/{first_id}/resume"), "{}");
    assert!(status.contains("200"), "expected 200, got {status}: {body}");
    let resumed: Value = serde_json::from_str(&body).expect("valid resume JSON");
    assert_eq!(resumed["ended"], false);
    assert_eq!(resumed["cleared_ended"], true);
    assert!(resumed["command"].as_str().is_some_and(|c| c.contains(&first_id)));

    // Custom MCP servers CRUD + sandbox validation approval gate
    let (status, _, body) = http_get(addr, "/api/local/mcp-servers");
    assert!(status.contains("200"), "expected 200, got {status}: {body}");
    let mcp_list: Value = serde_json::from_str(&body).expect("valid mcp list JSON");
    assert!(mcp_list["servers"].as_array().is_some_and(|a| !a.is_empty()));

    let (status, _, body) = http_post(
        addr,
        "/api/local/mcp-servers",
        r#"{"id":"test-http","name":"Test HTTP MCP","transport":{"kind":"http","url":"https://example.com/mcp"}}"#,
    );
    assert!(status.contains("201"), "expected 201, got {status}: {body}");
    let created: Value = serde_json::from_str(&body).expect("valid created mcp JSON");
    assert_eq!(created["id"], "test-http");
    assert_eq!(created["enabled"], false);

    // Unapproved validate must fail
    let (status, _, body) = http_post(
        addr,
        "/api/local/mcp-servers/test-http/validate",
        r#"{"command_approved":false}"#,
    );
    assert!(status.contains("400"), "expected 400 without approval, got {status}: {body}");

    // Approved validate returns discovered tools
    let (status, _, body) = http_post(
        addr,
        "/api/local/mcp-servers/test-http/validate",
        r#"{"command_approved":true}"#,
    );
    assert!(status.contains("200"), "expected 200 with approval, got {status}: {body}");
    let val: Value = serde_json::from_str(&body).expect("valid validation JSON");
    assert_eq!(val["ok"], true);
    assert!(val["tools"].as_array().is_some_and(|t| !t.is_empty()));

    // Toggle enabled
    let (status, _, body) = http_put(
        addr,
        "/api/local/mcp-servers/test-http/enabled",
        r#"{"enabled":true}"#,
    );
    assert!(status.contains("200"), "expected 200 on toggle, got {status}: {body}");
    let toggled: Value = serde_json::from_str(&body).expect("valid toggle JSON");
    assert_eq!(toggled["enabled"], true);

    // Delete
    let (status, _, body) = http_request(addr, "DELETE", "/api/local/mcp-servers/test-http", None);
    assert!(status.contains("200"), "expected 200 on delete, got {status}: {body}");
    let deleted: Value = serde_json::from_str(&body).expect("valid delete JSON");
    assert_eq!(deleted["deleted"], true);

    handle.stop();
}

#[test]
fn sessions_view_detail_end_and_resume_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping sessions_view_detail_end_and_resume_in_headless_browser: no headless browser installed");
        return;
    };

    let driver_js = r##"
    async function findSessionsInSearch(level, open = false) {
      if (document.body.dataset.rail === "away") {
        document.getElementById("chat-threads-btn")?.click();
        await waitForState(() => document.body.dataset.rail === "over", "rail drawer open at " + level);
      }
      document.getElementById("cmd-palette-btn")?.click();
      const input = await waitForState(() => document.getElementById("cmd-palette")?.open && document.getElementById("cmd-palette-input"), "Search open at " + level);
      if (!input) return;
      input.value = "Session history";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      const opt = await waitForState(() => document.getElementById("cmd-opt-view-sessions"), "Session history in Search at " + level);
      (open && opt ? opt : document.getElementById("cmd-palette-close"))?.click();
      await waitForState(() => !document.getElementById("cmd-palette")?.open, "Search closed at " + level);
      if (open && (document.body.dataset.rail === "over" || document.getElementById("main")?.inert)) {
        issues.push("opening Session history from Search left the rail drawer covering the page");
      } else if (!open && document.body.dataset.rail === "over") {
        document.getElementById("rail-collapse-btn")?.click();
        await waitForState(() => document.body.dataset.rail === "away", "rail drawer closed at " + level);
      }
    }

    // 1. Session history is reachable from Search at every level.
    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");
    document.querySelector('button[data-level-choice="chat"]')?.click();
    await waitForState(() => document.documentElement.dataset.level === "chat", "Chat level active");
    await findSessionsInSearch("chat");
    document.querySelector('button[data-level-choice="work"]')?.click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Work level active");
    await findSessionsInSearch("work", true);
    await waitForState(() => document.querySelector(".session-row"), "Sessions rows rendered");
    const rows = Array.from(document.querySelectorAll(".session-row"));
    if (rows.length < 2) issues.push("expected at least 2 sessions, got " + rows.length);
    const firstRow = rows[0];
    const firstId = firstRow.dataset.sessionId;
    if (!firstRow.textContent.includes("/home/user/demo-repo")) {
      issues.push("session row missing folder path");
    }
    if (!firstRow.textContent.includes("Active")) {
      issues.push("session row missing Active status");
    }

    // 4. Click session to load detail turns.
    firstRow.click();
    await waitForState(
      () => document.querySelector('[data-session-turns="' + firstId + '"] .session-turn'),
      "Session turns rendered",
    );
    const turns = document.querySelectorAll('[data-session-turns="' + firstId + '"] .session-turn');
    if (turns.length < 2) issues.push("expected at least 2 turns in detail panel");

    // 5. End session and verify list + detail update immediately.
    const endBtn = document.querySelector('button[data-session-action="end"]');
    if (!endBtn) issues.push("missing End session button");
    endBtn?.click();
    await waitForState(
      () => {
        const updatedRow = document.querySelector('.session-row[data-session-id="' + firstId + '"]');
        return updatedRow && updatedRow.textContent.includes("Ended");
      },
      "Session marked Ended",
    );

    // 6. Resume session and verify safe resume command + Copy button + Active status restored.
    const resumeBtn = document.querySelector('button[data-session-action="resume"]');
    if (!resumeBtn) issues.push("missing Resume button");
    resumeBtn?.click();
    await waitForState(
      () => document.querySelector('[data-session-resume-box="' + firstId + '"] .cmd-box'),
      "Resume command box rendered",
    );
    const resumeBox = document.querySelector('[data-session-resume-box="' + firstId + '"]');
    if (!resumeBox?.textContent.includes(firstId)) {
      issues.push("resume command box missing session id");
    }
    const copyBtn = Array.from(resumeBox.querySelectorAll("button")).find((b) =>
      b.textContent.trim().startsWith("Copy"),
    );
    if (!copyBtn) issues.push("resume command box missing Copy button");
    await waitForState(
      () => {
        const updatedRow = document.querySelector('.session-row[data-session-id="' + firstId + '"]');
        return updatedRow && updatedRow.textContent.includes("Active");
      },
      "Session cleared Ended back to Active after Resume",
    );

    // 7. At Build level, Session history remains reachable from Search.
    window.location.hash = "#/settings";
    await waitForState(() => document.getElementById("settings-level-panel"), "Settings for Build");
    document.querySelector('button[data-level-choice="build"]')?.click();
    await waitForState(() => document.documentElement.dataset.level === "build", "Build level active");
    await findSessionsInSearch("build");

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/settings",
        "/sessions-e2e-driver.js",
        driver_js,
        "sessions-e2e-result",
        &[("1280,800", false), ("390,844", true)],
        12000,
    );
}

#[test]
fn plugins_custom_mcp_servers_crud_and_sandbox_confirm_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping plugins_custom_mcp_servers_crud_and_sandbox_confirm_in_headless_browser: no headless browser installed");
        return;
    };

    let driver_js = r##"
    function setInputValue(el, val) {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set;
      setter.call(el, val);
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }

    // 1. Plugins view renders Custom MCP Servers section.
    await waitForState(() => document.getElementById("custom-mcp-servers-panel"), "Custom MCP panel rendered");
    await waitForState(() => document.querySelector('[data-mcp-server-id="demo-fs"]'), "Initial fixture MCP server rendered");

    // 2. Add a local command (stdio) server via the form (starts disabled).
    setInputValue(document.getElementById("mcp-server-id"), "local-helper");
    setInputValue(document.getElementById("mcp-server-name"), "Local helper");
    setInputValue(document.getElementById("mcp-server-command"), "/usr/local/bin/mcp-local");
    setInputValue(document.getElementById("mcp-server-args"), "--safe --read-only");
    document.querySelector('#mcp-add-form button[type="submit"]').click();

    await waitForState(
      () => document.querySelector('[data-mcp-server-id="local-helper"]'),
      "Added local-helper server",
    );
    const card = document.querySelector('[data-mcp-server-id="local-helper"]');
    if (!card.textContent.includes("Disabled")) {
      issues.push("newly added server should start Disabled");
    }

    // 3. Test in sandbox requires explicit confirmation showing exact command before calling /validate.
    const testBtn = card.querySelector('button[data-mcp-action="test"]');
    testBtn?.click();
    await waitForState(
      () => document.querySelector('[data-mcp-confirm="local-helper"]'),
      "Sandbox confirmation box shown",
    );
    const confirmBox = document.querySelector('[data-mcp-confirm="local-helper"]');
    if (!confirmBox.textContent.includes("/usr/local/bin/mcp-local --safe --read-only")) {
      issues.push("confirmation box missing exact command and args");
    }
    if (document.querySelector('[data-mcp-validation-result="local-helper"]')) {
      issues.push("validation ran before explicit confirmation");
    }

    // 4. Approve sandbox test and verify discovered tools display.
    confirmBox.querySelector('button[data-mcp-action="confirm-validate"]')?.click();
    await waitForState(
      () => document.querySelector('[data-mcp-validation-result="local-helper"] .mcp-discovered-tool'),
      "Discovered tools displayed",
    );
    const toolsText = document.querySelector('[data-mcp-validation-result="local-helper"]').textContent;
    if (!toolsText.includes("list_files") || !toolsText.includes("read_file")) {
      issues.push("expected list_files and read_file in discovered tools, got: " + toolsText);
    }

    // 5. Toggle enabled.
    const toggleBtn = document.querySelector('[data-mcp-server-id="local-helper"] button[data-mcp-action="toggle"]');
    toggleBtn?.click();
    await waitForState(
      () => document.querySelector('[data-mcp-server-id="local-helper"]')?.textContent.includes("Enabled"),
      "Server toggled to Enabled",
    );

    // 6. Remove server.
    const removeBtn = document.querySelector('[data-mcp-server-id="local-helper"] button[data-mcp-action="remove"]');
    removeBtn?.click();
    await waitForState(
      () => !document.querySelector('[data-mcp-server-id="local-helper"]'),
      "Server removed from list",
    );

    // 7. Switch form to HTTP/SSE URL and add an HTTP server.
    document.querySelector('button[data-mcp-kind="http"]')?.click();
    await waitForState(() => document.getElementById("mcp-server-url"), "HTTP URL input shown");
    setInputValue(document.getElementById("mcp-server-id"), "remote-docs");
    setInputValue(document.getElementById("mcp-server-name"), "Remote docs");
    setInputValue(document.getElementById("mcp-server-url"), "https://example.com/mcp");
    document.querySelector('#mcp-add-form button[type="submit"]').click();
    await waitForState(
      () => document.querySelector('[data-mcp-server-id="remote-docs"]'),
      "Added remote-docs HTTP server",
    );

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/plugins",
        "/plugins-mcp-e2e-driver.js",
        driver_js,
        "plugins-mcp-e2e-result",
        &[("1280,800", false), ("390,844", true)],
        12000,
    );
}

#[test]
fn first_steps_actions_run_live_checks_directly_from_web_page() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping first_steps live actions test: no headless browser installed");
        return;
    };

    let driver_js = r##"
    await waitForState(
      () =>
        document.querySelector('.first-steps-view[data-loaded="true"]') &&
        document.getElementById("first-step-check-computer-btn"),
      "First steps view with Check now button loaded",
    );

    const fetchedUrls = [];
    const origFetch = window.fetch.bind(window);
    window.fetch = function(input, init) {
      const url = typeof input === "string" ? input : input && input.url ? input.url : "";
      fetchedUrls.push(url);
      return origFetch(input, init);
    };

    // Click Check now in Step 1 and verify live API calls + inline status + done state.
    document.getElementById("first-step-check-computer-btn").click();
    const liveStatus = await waitForState(
      () => document.querySelector('#first-step-computer-live-status[data-status="ok"]'),
      "Inline live check passed status rendered",
    );
    if (!liveStatus) return;

    if (!fetchedUrls.some((u) => u.includes("/api/health"))) {
      issues.push("Check now did not call /api/health; fetched=" + JSON.stringify(fetchedUrls));
    }
    if (!fetchedUrls.some((u) => u.includes("/api/local/models?fresh=1"))) {
      issues.push("Check now did not call /api/local/models?fresh=1; fetched=" + JSON.stringify(fetchedUrls));
    }
    const computerCard = document.getElementById("first-step-computer");
    if (!computerCard || computerCard.dataset.state !== "done") {
      issues.push("Step 1 should be marked done after live check, got: " + (computerCard ? computerCard.dataset.state : "missing"));
    }
    const liveText = liveStatus.textContent || "";
    if (!liveText.includes("Live check passed")) {
      issues.push("Expected live check pass message, got: " + liveText);
    }

    // Verify direct action links to Chat, Templates, and Factories.
    const openChat = document.getElementById("first-step-open-chat");
    const openTemplates = document.getElementById("first-step-open-templates");
    const openFactories = document.getElementById("first-step-open-factories");
    if (!openChat || openChat.getAttribute("href") !== "#/chat") {
      issues.push("Missing or wrong Open Chat link");
    }
    if (!openTemplates || openTemplates.getAttribute("href") !== "#/templates") {
      issues.push("Missing or wrong Pick a Template link");
    }
    if (!openFactories || openFactories.getAttribute("href") !== "#/factories") {
      issues.push("Missing or wrong Open Factories link");
    }

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("First steps horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }

    // Clicking Pick a Template navigates directly to #/templates.
    if (openTemplates) {
      openTemplates.click();
      await waitForState(() => window.location.hash === "#/templates", "Navigated to #/templates");
    }
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::ModelFoundNoLane,
        "#/first-steps",
        "/first-steps-live-actions-driver.js",
        driver_js,
        "first-steps-live-actions-result",
        &[("1280,800", false), ("390,844", true)],
        12000,
    );
}

#[test]
fn makers_ui_builds_validated_skill_and_disabled_mcp_server_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping makers headless test: no headless browser installed");
        return;
    };

    let driver_js = r##"
    function setInputValue(el, val) {
      el.value = val;
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }

    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Switched to Work level");

    window.location.hash = "#/factories";
    await waitForState(
      () =>
        document.getElementById("makers-panel") &&
        document.getElementById("makers-rules-row") &&
        document.getElementById("maker-skill-form") &&
        document.getElementById("maker-mcp-form"),
      "Makers panel loaded in Factories view",
    );

    // Plain vocabulary check.
    const visibleText = (document.getElementById("main-content").innerText || "").toLowerCase();
    for (const bad of ["lane", "tier", "harness", "maker"]) {
      if (new RegExp("\\b" + bad + "\\b", "i").test(visibleText)) {
        issues.push("Factories/Makers view contains forbidden word: " + bad);
      }
    }

    // 1. Skill Maker: build & validate skill.
    setInputValue(document.getElementById("maker-skill-name"), "release-notes");
    setInputValue(document.getElementById("maker-skill-description"), "Summarize user-facing changes");
    setInputValue(document.getElementById("maker-skill-instructions"), "List improvements first, then fixes.");
    document.getElementById("maker-skill-submit").click();

    const skillRes = await waitForState(
      () => document.querySelector('#maker-skill-result[data-valid="true"]'),
      "Skill Maker validation result rendered",
    );
    if (!skillRes) return;
    const skillText = skillRes.textContent || "";
    if (!skillText.includes("/home/user/.eva/skills-staged/release-notes")) {
      issues.push("Skill Maker result missing staged path: " + skillText);
    }
    if (!skillText.includes("Not enabled yet")) {
      issues.push("Skill Maker result missing disabled notice: " + skillText);
    }

    // 2. MCP Maker: blocked until sandbox approval checkbox is checked.
    setInputValue(document.getElementById("maker-mcp-id"), "notes-helper");
    setInputValue(document.getElementById("maker-mcp-name"), "Notes Helper");
    setInputValue(document.getElementById("maker-mcp-tool-name"), "list_notes");
    setInputValue(document.getElementById("maker-mcp-tool-description"), "List recent workspace notes");
    document.getElementById("maker-mcp-submit").click();

    await waitForState(() => document.getElementById("maker-mcp-error"), "MCP Maker approval error shown");
    if (document.getElementById("maker-mcp-result")) {
      issues.push("MCP Maker should not succeed before sandbox approval checkbox is checked");
    }

    // Approve sandbox testing and submit.
    const approveBox = document.getElementById("maker-mcp-approve");
    approveBox.checked = true;
    approveBox.dispatchEvent(new Event("change", { bubbles: true }));
    document.getElementById("maker-mcp-submit").click();

    const mcpRes = await waitForState(
      () => document.querySelector('#maker-mcp-result[data-enabled="false"]'),
      "MCP Maker disabled server + tools rendered",
    );
    if (!mcpRes) return;
    const mcpText = mcpRes.textContent || "";
    if (!mcpText.includes("enabled: false") || !mcpText.includes("Not enabled yet")) {
      issues.push("MCP Maker result missing enabled: false notice: " + mcpText);
    }
    if (!mcpText.includes("list_notes") || !mcpText.includes("List recent workspace notes")) {
      issues.push("MCP Maker result missing discovered tool details: " + mcpText);
    }

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("Makers horizontal overflow: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/settings",
        "/makers-e2e-driver.js",
        driver_js,
        "makers-e2e-result",
        &[("1280,800", false), ("390,844", true)],
        15000,
    );
}

#[test]
fn ux_upgrade_elements_present_and_safe() {
    let html = std::str::from_utf8(eva_web::asset("index.html").expect("index.html").bytes)
        .expect("utf-8 index.html");
    for needle in [
        "id=\"signin-remember\"",
        "id=\"nav-new\"",
        "id=\"one-list\"",
        "id=\"nav-connections\"",
        "id=\"nav-settings\"",
        "id=\"nav-factories\"",
        "id=\"chat-threads-badge\"",
        "id=\"cmd-palette\"",
        "id=\"cmd-palette-btn\"",
        "eva setup token --copy",
    ] {
        assert!(html.contains(needle), "index.html missing {needle}");
    }

    let settings_js = std::str::from_utf8(
        eva_web::asset("ui/view-settings.js")
            .expect("view-settings.js")
            .bytes,
    )
    .expect("utf-8 view-settings.js");
    for needle in [
        "settings-maintenance-panel",
        "eva update --check",
        "eva doctor",
        "eva shortcut",
    ] {
        assert!(settings_js.contains(needle), "view-settings.js missing {needle}");
    }

    let api_js = std::str::from_utf8(eva_web::asset("ui/api.js").expect("api.js").bytes)
        .expect("utf-8 api.js");
    assert!(api_js.contains("fetchUpdateStatus"));
    assert!(api_js.contains("/api/local/update-status"));

    for path in ["ui/app.js", "ui/api.js", "ui/view-settings.js"] {
        let src = std::str::from_utf8(eva_web::asset(path).expect(path).bytes).expect("utf-8");
        for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"] {
            assert!(
                !src.contains(forbidden),
                "{path} must never use {forbidden}"
            );
        }
    }
}

#[test]
fn ux_upgrade_mode_switcher_command_palette_and_maintenance_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping ux_upgrade_mode_switcher_command_palette_and_maintenance_in_headless_browser: no headless browser installed");
        return;
    };

    let driver_js = r##"
    await waitForState(
      () => document.querySelector("#settings-maintenance-panel .maintenance-commands"),
      "Maintenance & updates panel rendered in Settings",
    );

    const maint = document.getElementById("settings-maintenance-panel");
    const maintText = maint ? maint.textContent || "" : "";
    for (const expected of [
      "Maintenance & updates",
      "Current version",
      "System",
      "Data folder",
      "Settings file",
      ".previous",
      "eva update --check",
      "eva doctor",
      "eva shortcut",
    ]) {
      if (!maintText.includes(expected)) {
        issues.push("Maintenance panel missing: " + expected);
      }
    }

    // 1. Rail controls and Settings Pages links are always available on desktop and tablet
    if (window.innerWidth > 860) {
      await waitForState(() => document.querySelector("#one-list .chat-thread-item"), "One list loaded");
      for (const spaceId of ["nav-new", "cmd-palette-btn", "nav-routines", "nav-agents", "nav-factories", "nav-connections", "nav-settings"]) {
        const node = document.getElementById(spaceId);
        if (!node || node.hidden) {
          issues.push("rail control missing or hidden: " + spaceId);
        }
      }
      for (const href of ["#/models", "#/machines", "#/computer", "#/usage", "#/terminal", "#/first-steps"]) {
        if (!document.querySelector('#settings-pages-panel a[href="' + href + '"]')) {
          issues.push("Settings Pages panel missing link: " + href);
        }
      }
      const chatChoice = document.querySelector('button[data-level-choice="chat"]');
      const workChoice = document.querySelector('button[data-level-choice="work"]');
      const buildChoice = document.querySelector('button[data-level-choice="build"]');
      chatChoice?.click();
      await waitForState(
        () => document.documentElement.dataset.level === "chat" && !document.getElementById("nav-routines").hidden,
        "Essentials active and Routines still listed",
      );
      workChoice?.click();
      await waitForState(
        () => document.documentElement.dataset.level === "work" && !document.getElementById("nav-routines").hidden,
        "All options active and Routines nav visible",
      );
      buildChoice?.click();
      await waitForState(
        () => document.documentElement.dataset.level === "build",
        "Everything level active",
      );
      chatChoice?.click();
      await waitForState(() => document.documentElement.dataset.level === "chat", "Reset to Essentials level");
    }

    // 2. Search (command palette): open via button, filter, keyboard nav, no change of level
    const palette = document.getElementById("cmd-palette");
    const paletteBtn = document.getElementById("cmd-palette-btn");
    const paletteInput = document.getElementById("cmd-palette-input");
    if (!palette || !paletteBtn || !paletteInput) {
      issues.push("missing command palette elements");
    } else {
      if (document.body.dataset.rail === "away") {
        document.getElementById("chat-threads-btn").click();
        await waitForState(() => document.body.dataset.rail === "over", "Drawer opened on narrow viewport");
      }
      paletteBtn.click();
      await waitForState(() => palette.open, "Command palette opened via button");
      const levelBefore = document.documentElement.dataset.level;

      paletteInput.value = "routines";
      paletteInput.dispatchEvent(new Event("input", { bubbles: true }));
      await waitForState(
        () => document.getElementById("cmd-opt-view-routines")?.getAttribute("aria-selected") === "true",
        "Command palette filtered to Routines",
      );
      paletteInput.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
      await waitForState(
        () => !palette.open && window.location.hash === "#/routines",
        "Command palette jumped to #/routines",
      );
      if (window.innerWidth <= 860 && document.body.dataset.rail === "over") {
        issues.push("Rail drawer stayed open over page after jumping via Search");
      }
      if (document.documentElement.dataset.level !== levelBefore) {
        issues.push("Jumping to a page changed the level: " + document.documentElement.dataset.level);
      }

      // Open via Ctrl+K, navigate with ArrowDown, close with Escape
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true }));
      await waitForState(() => palette.open, "Command palette opened via Ctrl+K");
      paletteInput.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
      const activeId = paletteInput.getAttribute("aria-activedescendant") || "";
      if (!activeId.startsWith("cmd-opt-")) {
        issues.push("ArrowDown did not update aria-activedescendant: " + activeId);
      }
      paletteInput.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      await waitForState(() => !palette.open, "Command palette closed via Escape");
    }

    // 3. Responsive overflow check across 1280px, 1024px, 390px, and 375px
    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("Horizontal overflow at " + window.innerWidth + "px: scrollWidth=" + document.documentElement.scrollWidth);
    }
"##;

    run_headless_driver(
        browser_bin,
        "#/settings",
        "/ux-upgrade-driver.js",
        driver_js,
        "ux-upgrade-result",
        &[("1280,800", false), ("1024,768", false), ("390,844", true), ("375,667", false)],
        15000,
    );
}

#[test]
fn preview_work_level_lowers_from_the_browser_and_refuses_raising() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    let (_, _, body) = http_get(addr, "/api/health");
    let health: Value = serde_json::from_str(&body).expect("health JSON");
    assert!(
        health["features"]
            .as_array()
            .is_some_and(|f| f.iter().any(|v| v == "work_level")),
        "health features must list work_level: {health}"
    );

    let (status, _, body) = http_get(addr, "/api/local/work-level");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let wl: Value = serde_json::from_str(&body).expect("safety level JSON");
    assert_eq!(wl["level"], "balanced");
    let ids: Vec<&str> = wl["levels"]
        .as_array()
        .expect("levels array")
        .iter()
        .filter_map(|l| l["id"].as_str())
        .collect();
    assert_eq!(ids, ["safe", "balanced", "turbo"]);
    for lvl in wl["levels"].as_array().unwrap() {
        for key in ["title", "tagline", "summary"] {
            assert!(lvl[key].as_str().is_some_and(|t| !t.is_empty()), "level {lvl} missing {key}");
        }
        assert!(lvl["without_asking"].is_array() && lvl["asks_first"].is_array());
        assert!(lvl["factory_levels"].is_array());
    }
    assert_eq!(wl["raise_commands"], serde_json::json!({ "turbo": "eva level turbo" }));
    assert!(!wl["history"].as_array().expect("history").is_empty());

    // Factories carry the level they really run at.
    let (_, _, body) = http_get(addr, "/api/local/factories");
    let factories: Value = serde_json::from_str(&body).expect("factories JSON");
    for f in factories["factories"].as_array().expect("factories") {
        assert_eq!(f["effective_level"], f["level"], "effective level: {f}");
        assert!(f.get("level_note").is_none(), "no note when not capped: {f}");
    }

    // Raising from the browser is refused and names the command for the computer.
    let (status, _, body) = http_put(addr, "/api/local/work-level", r#"{"level":"turbo"}"#);
    assert_eq!(status, "HTTP/1.1 403 Forbidden");
    let refused: Value = serde_json::from_str(&body).expect("refusal JSON");
    assert_eq!(refused["code"], "raise_on_computer");
    assert_eq!(refused["command"], "eva level turbo");
    assert!(refused["error"].as_str().unwrap_or("").contains("eva level turbo"));

    let (status, _, body) = http_put(addr, "/api/local/work-level", r#"{"level":"warp"}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let unknown: Value = serde_json::from_str(&body).expect("unknown JSON");
    assert_eq!(unknown["code"], "unknown_level");

    // Factory levels above the ceiling answer 409 with the needed level and the command.
    let (status, _, body) = http_put(
        addr,
        "/api/local/factories/demo-app/level",
        r#"{"level":"autonomous","confirm":"demo-app","minutes_per_run":20,"runs_at_once":1,"runs_per_day":5}"#,
    );
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    let above: Value = serde_json::from_str(&body).expect("above JSON");
    assert_eq!(above["code"], "above_work_level");
    assert_eq!(above["work_level"], "balanced");
    assert_eq!(above["needs"], "turbo");
    assert_eq!(above["command"], "eva level turbo");

    // Lowering works and is recorded, newest first.
    let (status, _, body) = http_put(addr, "/api/local/work-level", r#"{"level":"safe"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let lowered: Value = serde_json::from_str(&body).expect("lowered JSON");
    assert_eq!(lowered["level"], "safe");
    assert_eq!(lowered["set_from"], "app");
    assert_eq!(lowered["history"][0]["from"], "balanced");
    assert_eq!(lowered["history"][0]["to"], "safe");
    assert_eq!(lowered["history"][0]["set_from"], "app");
    assert_eq!(
        lowered["raise_commands"],
        serde_json::json!({ "balanced": "eva level balanced", "turbo": "eva level turbo" })
    );

    let (status, _, body) = http_post(
        addr,
        "/api/local/factories/prepare",
        r#"{"folder":"/home/user/demo-repo","name":"demo-two","checks":["cargo test"],"level":"assisted"}"#,
    );
    assert_eq!(status, "HTTP/1.1 409 Conflict");
    let above: Value = serde_json::from_str(&body).expect("prepare refusal JSON");
    assert_eq!(above["needs"], "balanced");

    // A factory saved at a higher level runs capped, with a plain note.
    let (status, _, _) = http_post(addr, "/api/preview/work-level", r#"{"level":"turbo"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (status, _, _) = http_put(
        addr,
        "/api/local/factories/demo-app/level",
        r#"{"level":"autonomous","confirm":"demo-app","minutes_per_run":20,"runs_at_once":1,"runs_per_day":5}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (status, _, _) = http_put(addr, "/api/local/work-level", r#"{"level":"balanced"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let (_, _, body) = http_get(addr, "/api/local/factories");
    let factories: Value = serde_json::from_str(&body).expect("factories JSON");
    let demo = factories["factories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "demo-app")
        .expect("demo-app");
    assert_eq!(demo["level"], "autonomous");
    assert_eq!(demo["effective_level"], "assisted");
    assert_eq!(
        demo["level_note"],
        "Runs as Assisted because this computer is at the Balanced level."
    );
    let (_, _, body) = http_get(addr, "/api/local/factories/demo-app/graph");
    let graph: Value = serde_json::from_str(&body).expect("graph JSON");
    assert_eq!(graph["effective_level"], "assisted");
    assert!(graph["level_note"].is_string());

    let (_, _, body) = http_get(addr, "/api/local/work-level");
    let wl: Value = serde_json::from_str(&body).expect("safety level JSON");
    let history = wl["history"].as_array().expect("history");
    assert_eq!(history[0]["to"], "balanced");
    assert_eq!(history[1]["to"], "turbo");
    assert_eq!(history[1]["set_from"], "computer");

    handle.stop();
}

#[test]
fn work_level_ui_uses_daemon_route_names_and_plain_words() {
    let read = |path: &str| {
        std::str::from_utf8(eva_web::asset(path).unwrap_or_else(|| panic!("missing {path}")).bytes)
            .expect("utf-8")
            .to_string()
    };
    let api_js = read("ui/api.js");
    assert!(api_js.contains("\"/api/local/work-level\""));
    let app_js = read("ui/app.js");
    assert!(app_js.contains("healthHasFeature(\"work_level\")"));
    let settings = read("ui/view-settings.js");
    assert!(settings.contains("isHigher && !trialPage"));
    assert!(settings.contains("This trial has its own safety level."));
    assert!(settings.contains("If your launcher offers Trial safety"));
    assert!(read("ui/view-work.js").contains("If your launcher offers Trial safety"));
    assert!(settings.contains("then type turbo to confirm."));
    let html = read("index.html");
    assert!(html.contains("id=\"work-level-banner\""));
    assert!(html.contains(
        "This computer is in Turbo: workers can change or delete files without asking. Work sessions and agents may still ask."
    ));
    for path in [
        "ui/view-settings.js",
        "ui/view-first-steps.js",
        "ui/view-factories.js",
        "ui/components.js",
        "index.html",
    ] {
        let lower = read(path).to_ascii_lowercase();
        for bad in ["yolo", "sandbox escape", "enum"] {
            let hits: Vec<&str> = lower
                .lines()
                .filter(|l| l.contains("work-level") || l.contains("safety level") || l.contains("worklevel"))
                .filter(|l| l.contains(bad))
                .collect();
            assert!(hits.is_empty(), "{path} uses {bad:?} near the safety level: {hits:?}");
        }
    }
}

/// The text of one top-level JavaScript function: from its signature to the closing brace at
/// the start of a line. Works with Windows line endings too, as a Windows checkout has them.
fn js_function<'a>(source: &'a str, signature: &str) -> &'a str {
    let start = source
        .find(signature)
        .unwrap_or_else(|| panic!("missing function {signature}"));
    let rest = &source[start..];
    let mut end = 0;
    for line in rest.split_inclusive('\n') {
        end += line.len();
        if line.trim_end_matches(['\r', '\n']) == "}" {
            return &rest[..end];
        }
    }
    panic!("no end found for {signature}")
}

#[test]
fn js_function_reads_unix_and_windows_line_endings() {
    let unix = "const a = 1;\nfunction f() {\n  if (a) {\n    return 1;\n  }\n}\nfunction g() {}\n";
    assert_eq!(js_function(unix, "function f() {"), "function f() {\n  if (a) {\n    return 1;\n  }\n}\n");
    let windows = unix.replace('\n', "\r\n");
    assert_eq!(
        js_function(&windows, "function f() {"),
        "function f() {\r\n  if (a) {\r\n    return 1;\r\n  }\r\n}\r\n"
    );
}

#[test]
fn phone_panel_ui_uses_daemon_routes_safe_qr_and_plain_words() {
    let read = |path: &str| {
        std::str::from_utf8(eva_web::asset(path).unwrap_or_else(|| panic!("missing {path}")).bytes)
            .expect("utf-8")
            .to_string()
    };
    let api_js = read("ui/api.js");
    assert!(api_js.contains("request(\"/api/local/phone/pair\", { method: \"POST\""));
    assert!(api_js.contains("request(\"/api/local/phone/pair\")"));
    assert!(api_js.contains("request(\"/api/local/phone/pair\", { method: \"DELETE\" })"));
    let app_js = read("ui/app.js");

    // The claim route trades a one-time code for the sign-in token. The web interface may call
    // it in exactly one place: `claimPairCode` in ui/api.js, without a token, for a code from
    // `eva connect` that a person chose to use.
    let claim_route = "/api/pair/claim";
    for path in eva_web::asset_paths() {
        let Ok(text) = std::str::from_utf8(eva_web::asset(path).unwrap().bytes) else {
            continue;
        };
        if path != "ui/api.js" {
            assert!(
                !text.contains(claim_route),
                "{path} must not name the claim route"
            );
        }
    }
    for path in ["ui/app.js", "ui/view-settings.js"] {
        assert!(
            !read(path).contains(claim_route),
            "{path} must not call the claim route"
        );
    }
    assert_eq!(
        api_js.matches(claim_route).count(),
        1,
        "ui/api.js names the claim route once"
    );
    let claim_fn = js_function(&api_js, "export function claimPairCode(");
    assert!(
        claim_fn.contains("request(\"/api/pair/claim\", {")
            && claim_fn.contains("method: \"POST\""),
        "the claim route is called only inside claimPairCode: {claim_fn}"
    );
    assert!(
        claim_fn.contains("skipAuth: true"),
        "the claim is sent without the token: {claim_fn}"
    );
    for bad in ["getToken", "Authorization", "Storage"] {
        assert!(!claim_fn.contains(bad), "claimPairCode must not use {bad}");
    }

    // A connect link's code leaves the address before anything else reads the address.
    let boot = js_function(&app_js, "async function boot() {");
    let take_at = boot
        .find("takePairCodeFromHash(")
        .expect("boot takes the code from the address");
    for later in [
        "parseHash(window.location.hash)",
        "wireShellControls(",
        "fetchHealth(",
        "applyTheme(",
    ] {
        let at = boot
            .find(later)
            .unwrap_or_else(|| panic!("boot must call {later}"));
        assert!(take_at < at, "boot must take the pair code before {later}");
    }
    let take = js_function(&app_js, "function takePairCodeFromHash() {");
    let replace_at = take
        .find("history.replaceState(null, \"\", window.location.pathname + window.location.search + go)")
        .expect("the code is taken out of the address with history.replaceState");
    let keep_at = take
        .find("pendingPairCode =")
        .expect("the code is kept in a variable");
    assert!(
        replace_at < keep_at,
        "the address is cleaned before the code is kept"
    );
    // A link pasted into a tab that already shows Eva only fires `hashchange`.
    let on_hash = app_js
        .split("window.addEventListener(\"hashchange\", () => {")
        .nth(1)
        .and_then(|rest| rest.split("\n  });").next())
        .expect("hashchange listener");
    let take_at = on_hash
        .find("takePairCodeFromHash(")
        .expect("hashchange takes the code too");
    assert!(
        take_at
            < on_hash
                .find("handleRouteChange(")
                .expect("hashchange renders the route")
    );

    // Nothing claims by itself: taking the code, starting up and showing the sign-in page never
    // send it. Only the person's click (or their own paste and Sign in) does. The page of another
    // computer's Eva is not this case: see web_visit.rs.
    assert_eq!(
        app_js.matches("claimPairCode(").count(),
        1,
        "one place claims"
    );
    assert!(js_function(&app_js, "async function connectWithPairCode(")
        .contains("await claimPairCode(code)"));
    let open_link = js_function(&app_js, "function openPairLink() {");
    let show_sign_in = js_function(&app_js, "function showSignIn(");
    for (name, body) in [
        ("boot", boot),
        ("takePairCodeFromHash", take),
        ("openPairLink", open_link),
        ("showSignIn", show_sign_in),
        ("the hashchange listener", on_hash),
    ] {
        for claim in [
            "claimPairCode(",
            "connectWithPairCode(",
            "connectPendingPairCode(",
        ] {
            assert!(
                !body.contains(claim),
                "{name} must not claim a code by itself ({claim})"
            );
        }
    }
    assert!(app_js.contains("pairConnectBtn.addEventListener(\"click\", connectPendingPairCode)"));
    // The claim itself happens after the address was cleaned.
    let connect_at = app_js.find("async function connectWithPairCode(").unwrap();
    assert!(app_js.find("function takePairCodeFromHash() {").unwrap() < connect_at);

    // The code is never written to the browser's storage: it lives in one variable.
    for (path, text) in [("ui/api.js", &api_js), ("ui/app.js", &app_js)] {
        for line in text.lines() {
            let lower = line.to_ascii_lowercase();
            let stores = [
                "setitem(",
                "writesession(",
                "writestorage(",
                "sessionstorage",
                "localstorage",
            ]
            .iter()
            .any(|w| lower.contains(w));
            if stores {
                assert!(
                    !lower.contains("pair") && !lower.contains("code"),
                    "{path} must not store a pair code: {line}"
                );
            }
        }
    }
    for line in api_js.lines().filter(|l| l.contains("setItem(")) {
        assert!(
            line.contains("setItem(TOKEN_KEY, clean)"),
            "ui/api.js stores only the sign-in token: {line}"
        );
    }
    for words in [
        "This link was used or has run out. On the server, run eva connect for a new one.",
        "Too many tries. Wait a few minutes, then run eva connect on the server again.",
        "This link was used or has run out. Run eva open for a new one.",
        "That code is not right. Run eva open for a new link.",
        "Too many tries. Wait a few minutes, then run eva open again.",
        "This browser could not be connected. Run eva open for a new link.",
        "This link is not complete. Run eva open for a new one.",
    ] {
        assert!(app_js.contains(words), "missing plain words {words:?}");
    }
    let html = read("index.html");
    for needle in [
        "Access token or one-time code",
        "id=\"signin-pair-card\"",
        "id=\"signin-pair-connect\" hidden>Connect this browser</button>",
        "<code>eva connect</code>",
        "Stay signed in on this browser",
    ] {
        assert!(html.contains(needle), "index.html missing {needle}");
    }

    assert!(app_js.contains("healthHasFeature(\"phone_pairing\")"), "Phone panel must be gated on phone_pairing");
    assert!(app_js.contains("setInterval(pollPhonePair, 2000)"), "a waiting code is checked every 2 s");
    assert!(app_js.contains("stopPhonePairTimers()"));

    let settings_js = read("ui/view-settings.js");
    assert!(settings_js.contains("id: \"settings-phone-panel\""));
    assert!(settings_js.contains("feature: \"phone_pairing\""), "settings map card must be gated too");
    // Panel order inside Connections: Phone immediately follows Connection (after Safety).
    let safety = settings_js.find("tagPanel(workLevel && workLevel.available ? buildWorkLevelPanel(workLevel) : null, \"safety\")").expect("safety panel call");
    let conn = settings_js
        .find("tagPanel(buildConnectionPanel({ authEnforced, signedIn, onSignOut }), \"connections\")")
        .expect("connection panel call");
    let phone = settings_js
        .find("tagPanel(phonePair && phonePair.available ? buildPhonePanel(phonePair) : null, \"connections\")")
        .expect("phone panel call");
    assert!(safety < conn && conn < phone, "Phone panel must follow the Connection panel inside Connections");
    // The code picture is shown through <img> from a data: address (no markup is injected).
    assert!(settings_js.contains("\"data:image/svg+xml;charset=utf-8,\" + encodeURIComponent(text)"));
    for bad in ["innerHTML", "outerHTML", "insertAdjacentHTML", "DOMParser"] {
        assert!(!settings_js.contains(bad), "view-settings.js must not use {bad}");
    }
    for words in [
        "Show a code",
        "The code works once and for 10 minutes",
        "Or open this link on the phone:",
        "Last phone connected: ",
        "Last browser connected: ",
        " is connected.",
        "Same network",
        "Internet",
    ] {
        assert!(
            settings_js.contains(words) || app_js.contains(words),
            "missing plain words {words:?}"
        );
    }
    let lower = settings_js.to_ascii_lowercase();
    for bad in ["bearer", "pairing token", "qr code"] {
        let hits: Vec<&str> = lower
            .lines()
            .filter(|l| l.contains("phone"))
            .filter(|l| l.contains("text:") || l.contains("desc:"))
            .filter(|l| l.contains(bad))
            .collect();
        assert!(hits.is_empty(), "Phone panel copy uses {bad:?}: {hits:?}");
    }

    // The code stays dark on white in dark mode: the box has a fixed white background.
    let css = read("css/components.css");
    let qr_rule = css
        .split(".phone-qr {")
        .nth(1)
        .and_then(|rest| rest.split('}').next())
        .expect(".phone-qr rule");
    assert!(qr_rule.contains("background: #ffffff;"), ".phone-qr must be white: {qr_rule}");
}

#[test]
fn preview_phone_pairing_start_status_cancel_and_claim() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    let (_, _, body) = http_get(addr, "/api/health");
    let health: Value = serde_json::from_str(&body).expect("health JSON");
    assert!(
        health["features"]
            .as_array()
            .is_some_and(|f| f.iter().any(|v| v == "phone_pairing")),
        "health features must list phone_pairing: {health}"
    );

    let (status, _, body) = http_get(addr, "/api/local/phone/pair");
    assert!(status.contains("200"), "{status}");
    let st: Value = serde_json::from_str(&body).expect("status JSON");
    assert_eq!(st["waiting"], false);
    assert!(st["expires_at"].is_null());
    assert_eq!(st["last_claim"]["device_name"], "Demo iPhone");
    assert_eq!(st["last_claim"]["kind"], "phone");
    assert!(st["waiting_for"].is_null());
    assert!(st["saved_urls"].is_array());

    let (status, _, body) = http_post(addr, "/api/local/phone/pair", "{}");
    assert!(status.contains("200"), "{status}");
    let start: Value = serde_json::from_str(&body).expect("start JSON");
    let code = start["code"].as_str().expect("code");
    assert_eq!(code.len(), 32);
    assert!(start["link"].as_str().unwrap().starts_with("eva://pair?v=1&name=studio&u="));
    assert!(start["link"].as_str().unwrap().ends_with(&format!("&code={code}")));
    assert_eq!(start["ttl_seconds"], 600);
    assert!(start["expires_at"].as_str().unwrap().ends_with('Z'));
    assert!(start["qr_svg"].as_str().unwrap().starts_with("<svg"));
    let kinds: Vec<&str> = start["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["same_network", "vpn", "internet"]);
    assert_eq!(start["urls"].as_array().unwrap().len(), 3);
    assert_eq!(start["listening"]["loopback_only"], false);

    // Status says a code is waiting, but never shows the code itself.
    let (_, _, body) = http_get(addr, "/api/local/phone/pair");
    assert!(!body.contains(code), "status must never contain the code: {body}");
    let st: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(st["waiting"], true);
    assert_eq!(st["waiting_for"], "phone");
    assert!(st["expires_at"].is_string());

    let (_, _, body) = http_request(addr, "DELETE", "/api/local/phone/pair", None);
    let cancelled: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(cancelled["cancelled"], true);
    let (_, _, body) = http_get(addr, "/api/local/phone/pair");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["waiting"], false);

    // The preview stands in for the phone: a claim needs a waiting code and is then remembered.
    let (status, _, _) = http_post(addr, "/api/preview/phone", r#"{"device_name":"Test iPhone"}"#);
    assert!(status.contains("410"), "{status}");
    let _ = http_post(addr, "/api/local/phone/pair", "{}");
    let (status, _, body) = http_post(addr, "/api/preview/phone", r#"{"device_name":"Test iPhone"}"#);
    assert!(status.contains("200"), "{status}");
    let st: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(st["waiting"], false);
    assert_eq!(st["last_claim"]["device_name"], "Test iPhone");
    assert_eq!(st["last_claim"]["kind"], "phone");
    // A browser that connected with a code from `eva connect` is remembered as a browser.
    let _ = http_post(addr, "/api/local/phone/pair", "{}");
    let (status, _, body) = http_post(
        addr,
        "/api/preview/phone",
        r#"{"device_name":"Firefox on Linux","kind":"browser"}"#,
    );
    assert!(status.contains("200"), "{status}");
    let st: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(st["last_claim"]["device_name"], "Firefox on Linux");
    assert_eq!(st["last_claim"]["kind"], "browser");

    // No address a phone can reach: notes, and no code.
    let _ = http_post(addr, "/api/preview/phone", r#"{"reachable":false}"#);
    let (_, _, body) = http_post(addr, "/api/local/phone/pair", "{}");
    let none: Value = serde_json::from_str(&body).unwrap();
    assert!(none["code"].is_null() && none["link"].is_null() && none["qr_svg"].is_null());
    assert_eq!(none["urls"], serde_json::json!([]));
    assert!(none["notes"].as_array().unwrap().len() >= 3);

    // An older Eva: health no longer lists the feature.
    let _ = http_post(addr, "/api/preview/phone", r#"{"feature":false}"#);
    let (_, _, body) = http_get(addr, "/api/health");
    assert!(!body.contains("phone_pairing"), "{body}");
    handle.stop();
}

#[test]
fn phone_panel_shows_code_counts_down_cancels_and_sees_the_phone_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping phone panel browser test: no headless browser installed");
        return;
    };

    let driver = r##"
    const panelText = () => (document.getElementById("settings-phone-panel")?.innerText || "");

    await waitForState(() => document.getElementById("settings-phone-panel"), "Phone panel shown");
    const conn = document.getElementById("settings-connection-panel");
    if (!conn || conn.nextElementSibling?.id !== "settings-phone-panel") {
      issues.push("Phone panel must come right after the Connection panel");
    }
    if (!document.querySelector('#settings-map [data-settings-map-item="phone"]')) {
      issues.push("Settings map must have a Phone card");
    }
    await waitForState(() => document.getElementById("settings-phone-last"), "Last phone shown");
    if (!document.getElementById("settings-phone-last").textContent.includes("Last phone connected: Demo iPhone")) {
      issues.push("Last phone line wrong: " + document.getElementById("settings-phone-last").textContent);
    }

    // 1. Show a code: picture, addresses, link and countdown.
    document.getElementById("settings-phone-start").click();
    const img = await waitForState(() => document.querySelector("#settings-phone-qr img.phone-qr-img"), "Code picture shown");
    if (img) {
      if (!img.src.startsWith("data:image/svg+xml")) issues.push("Code picture must be a data: SVG image");
      await waitForState(() => img.complete && img.naturalWidth > 0, "Code picture decoded");
      const qrBox = document.getElementById("settings-phone-qr");
      const bg = getComputedStyle(qrBox).backgroundColor;
      if (bg !== "rgb(255, 255, 255)") issues.push("Code picture box must be white, got " + bg);
    }
    const addrText = document.getElementById("settings-phone-addresses")?.innerText || "";
    for (const want of ["Same network", "http://192.168.1.20:4310", "VPN", "http://studio.tail1234.ts.net:4310", "Internet", "https://eva.example.com"]) {
      if (!addrText.includes(want)) issues.push("Addresses missing " + want + ": " + addrText);
    }
    const kinds = Array.from(document.querySelectorAll("#settings-phone-addresses [data-phone-address-kind]"))
      .map((li) => li.dataset.phoneAddressKind).join(",");
    if (kinds !== "same_network,vpn,internet") issues.push("Address order wrong: " + kinds);
    const link = document.getElementById("settings-phone-link")?.textContent || "";
    if (!link.startsWith("eva://pair?v=1&name=studio&u=")) issues.push("Link wrong: " + link);
    if (!panelText().includes("Or open this link on the phone:")) issues.push("Link label missing");
    const countdown = document.getElementById("settings-phone-countdown");
    const first = countdown ? countdown.textContent : "";
    if (!/^Works for (10:00|9:[0-5]\d) more$/.test(first)) issues.push("Countdown wrong: " + first);
    await waitForState(
      () => {
        const t = document.getElementById("settings-phone-countdown")?.textContent || "";
        return t && t !== first && /^Works for 9:[0-5]\d more$/.test(t);
      },
      "Countdown ticks down",
      8000,
    );
    if (!panelText().includes("not encrypted")) issues.push("Notes missing: " + panelText());

    // 2. Cancel: the code goes away and the daemon has no waiting code.
    document.getElementById("settings-phone-cancel").click();
    await waitForState(
      () => document.getElementById("settings-phone-start") && !document.getElementById("settings-phone-qr"),
      "Cancelled back to Show a code",
    );
    const afterCancel = await (await fetch("/api/local/phone/pair")).json();
    if (afterCancel.waiting !== false) issues.push("Cancel did not cancel the waiting code");

    // 3. A phone scans the code: the panel says it is connected.
    document.getElementById("settings-phone-start").click();
    await waitForState(() => document.getElementById("settings-phone-qr"), "Second code shown");
    await fetch("/api/preview/phone", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ device_name: "Test iPhone" }),
    });
    await waitForState(() => panelText().includes("Test iPhone is connected."), "Phone connected", 10000);
    if (document.getElementById("settings-phone-qr")) issues.push("Code picture must go away once a phone connected");
    await waitForState(
      () => (document.getElementById("settings-phone-last")?.textContent || "").includes("Test iPhone"),
      "Last phone updated",
    );

    // 3b. A browser connects with a code (as after `eva connect`): it is not called a phone.
    document.getElementById("settings-phone-start").click();
    await waitForState(() => document.getElementById("settings-phone-qr"), "Third code shown");
    await fetch("/api/preview/phone", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ device_name: "Firefox on Linux", kind: "browser" }),
    });
    await waitForState(
      () => (document.getElementById("settings-phone-last")?.textContent || "").includes("Last browser connected: Firefox on Linux"),
      "Last browser shown",
      10000,
    );
    if ((document.getElementById("settings-phone-last")?.textContent || "").includes("Last phone")) {
      issues.push("A browser must not be called the last phone");
    }

    // 4. No address a phone can reach: the notes say what to do, and no code is drawn.
    await fetch("/api/preview/phone", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ reachable: false }),
    });
    document.getElementById("settings-phone-start").click();
    await waitForState(() => document.getElementById("settings-phone-unreachable"), "Unreachable notes shown");
    const notes = document.getElementById("settings-phone-unreachable").innerText || "";
    if (!notes.includes("eva serve lan --apply") || !notes.includes("Tailscale") || !notes.includes("eva phone --url")) {
      issues.push("Unreachable notes incomplete: " + notes);
    }
    if (document.getElementById("settings-phone-qr")) issues.push("No code picture without an address");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/phone-panel.js",
        driver,
        "phone-panel-result",
        &[("1280,800", false), ("390,844", true)],
        12000,
    );

    // An older Eva without phone pairing: no panel and no map card.
    let hidden_driver = r##"
    if (!sessionStorage.getItem("phone-feature-off")) {
      sessionStorage.setItem("phone-feature-off", "1");
      await fetch("/api/preview/phone", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ feature: false }),
      });
      window.location.reload();
      await new Promise(() => {});
    }
    sessionStorage.removeItem("phone-feature-off");
    await waitForState(() => document.getElementById("settings-connection-panel"), "Settings loaded");
    if (document.getElementById("settings-phone-panel")) issues.push("Phone panel must be hidden without phone_pairing");
    if (document.querySelector('[data-settings-map-item="phone"]')) issues.push("Phone map card must be hidden without phone_pairing");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/phone-panel-hidden.js",
        hidden_driver,
        "phone-panel-hidden-result",
        &[("1280,800", false)],
        8000,
    );
}

// --- Model order and Eva's first pick (contract: GET/PUT/DELETE /api/models/order, PUT /api/workbench/route) ---

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or_else(|e| panic!("valid JSON ({e}): {body}"))
}

fn order_ids(order: &Value) -> Vec<String> {
    order["lanes"]
        .as_array()
        .expect("lanes array")
        .iter()
        .map(|l| l["id"].as_str().unwrap_or("").to_string())
        .collect()
}

fn lane_row<'a>(order: &'a Value, id: &str) -> &'a Value {
    order["lanes"]
        .as_array()
        .expect("lanes array")
        .iter()
        .find(|l| l["id"] == id)
        .unwrap_or_else(|| panic!("no lane {id} in {order}"))
}

/// A refusal: the status line, the code, a full plain sentence, and (when given) the lane it names.
fn assert_refusal(
    (status, _, body): (String, String, String),
    want_status: &str,
    want_code: &str,
    want_lane: Option<&str>,
) -> String {
    assert_eq!(status, format!("HTTP/1.1 {want_status}"), "status for {want_code}: {body}");
    let v = json_of(&body);
    assert_eq!(v["code"], want_code, "code: {body}");
    let sentence = v["error"].as_str().unwrap_or("").to_string();
    assert!(
        sentence.len() > 20 && sentence.contains(' ') && sentence.ends_with('.'),
        "error must be a full plain sentence: {sentence:?}"
    );
    if let Some(lane) = want_lane {
        assert_eq!(v["lane"], lane, "lane named in {body}");
    }
    sentence
}

#[test]
fn preview_model_order_get_put_delete_and_every_error_code() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    let (_, _, body) = http_get(addr, "/api/health");
    let health = json_of(&body);
    let features: Vec<&str> = health["features"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(features.contains(&"model_order"), "health must list model_order: {features:?}");
    assert!(features.contains(&"run_route_first_pick"), "health must list run_route_first_pick: {features:?}");

    // GET: the file order, the shape of every row, and what answers first.
    let (status, _, body) = http_get(addr, "/api/models/order");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let order = json_of(&body);
    assert_eq!(order["source"], "config");
    assert!(order["changed_at"].is_null() && order["changed_by"].is_null());
    assert_eq!(order["answers_first"], "local-gpu");
    assert_eq!(order_ids(&order), ["local-gpu", "vertex-main", "cli-backup", "remote-off"]);
    assert_eq!(order["config_order"], serde_json::json!(["local-gpu", "vertex-main", "cli-backup", "remote-off"]));
    assert!(order["notes"].is_array());
    for row in order["lanes"].as_array().unwrap() {
        for key in [
            "id", "label", "kind", "kind_label", "model", "fast_model", "host", "on", "off_by", "ready",
            "not_ready_reason", "read_only", "purposes",
        ] {
            assert!(row.get(key).is_some(), "row misses {key}: {row}");
        }
        assert!(matches!(row["kind"].as_str(), Some("vertex" | "openai" | "cli")), "kind: {row}");
    }
    let off = lane_row(&order, "remote-off");
    assert_eq!((off["on"].as_bool(), off["off_by"].as_str()), (Some(false), Some("config")));
    assert!(lane_row(&order, "cli-backup")["model"].is_null(), "a command-line model has no model name");

    // first: moves it to the front; the owner's choice is stored.
    let (status, _, body) = http_put(addr, "/api/models/order", r#"{"first":"vertex-main"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let order = json_of(&body);
    assert_eq!(order_ids(&order), ["vertex-main", "local-gpu", "cli-backup", "remote-off"]);
    assert_eq!((order["source"].as_str(), order["changed_by"].as_str()), (Some("owner"), Some("app")));
    assert!(order["changed_at"].is_string());
    assert_eq!(order["answers_first"], "vertex-main");
    // /api/local/lanes follows the order Eva uses now.
    let (_, _, body) = http_get(addr, "/api/local/lanes");
    let lanes = json_of(&body);
    assert_eq!(lanes["lanes"][0]["id"], "vertex-main", "lanes must follow the new order: {body}");

    // order: the listed ones first, the rest keep the file order after them.
    let (status, _, body) = http_put(addr, "/api/models/order", r#"{"order":["cli-backup"]}"#);
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    assert_eq!(order_ids(&json_of(&body)), ["cli-backup", "local-gpu", "vertex-main", "remote-off"]);

    // off: the full set; a model the owner left out shows enabled: false in /api/local/lanes.
    let (status, _, body) = http_put(addr, "/api/models/order", r#"{"off":["cli-backup"]}"#);
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let order = json_of(&body);
    let left = lane_row(&order, "cli-backup");
    assert_eq!((left["on"].as_bool(), left["off_by"].as_str()), (Some(false), Some("owner")));
    assert_eq!(order["answers_first"], "local-gpu", "the first model that is on and ready answers first");
    let (_, _, body) = http_get(addr, "/api/local/lanes");
    let lanes = json_of(&body);
    let cli = lanes["lanes"].as_array().unwrap().iter().find(|l| l["id"] == "cli-backup").unwrap();
    assert_eq!(cli["enabled"], false, "a model the owner left out shows enabled: false");
    assert_eq!(lanes["lanes"][0]["id"], "cli-backup", "it keeps its place in the order");

    // first takes a model out of the owner's off set; all three keys together.
    let (status, _, body) = http_put(
        addr,
        "/api/models/order",
        r#"{"order":["vertex-main"],"off":["local-gpu","cli-backup"],"first":"cli-backup"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let order = json_of(&body);
    assert_eq!(order_ids(&order), ["cli-backup", "vertex-main", "local-gpu", "remote-off"]);
    assert_eq!(lane_row(&order, "cli-backup")["off_by"], Value::Null);
    assert_eq!(lane_row(&order, "local-gpu")["off_by"], "owner");
    // A model off in the file stays off whatever is sent.
    let (status, _, body) = http_put(addr, "/api/models/order", r#"{"off":[]}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert_eq!(lane_row(&json_of(&body), "remote-off")["off_by"], "config");

    // Every refusal, each with its code and a sentence; nothing changes.
    let before = http_get(addr, "/api/models/order").2;
    assert_refusal(http_put(addr, "/api/models/order", "not json"), "400 Bad Request", "bad_request", None);
    assert_refusal(http_put(addr, "/api/models/order", "{}"), "400 Bad Request", "bad_request", None);
    assert_refusal(http_put(addr, "/api/models/order", r#"{"order":"local-gpu"}"#), "400 Bad Request", "bad_request", None);
    assert_refusal(http_put(addr, "/api/models/order", r#"{"off":[1]}"#), "400 Bad Request", "bad_request", None);
    assert_refusal(http_put(addr, "/api/models/order", r#"{"first":5}"#), "400 Bad Request", "bad_request", None);
    assert_refusal(
        http_put(addr, "/api/models/order", r#"{"order":["no-such-model"]}"#),
        "422 Unprocessable Entity",
        "unknown_lane",
        Some("no-such-model"),
    );
    assert_refusal(
        http_put(addr, "/api/models/order", r#"{"first":"no-such-model"}"#),
        "422 Unprocessable Entity",
        "unknown_lane",
        Some("no-such-model"),
    );
    assert_refusal(
        http_put(addr, "/api/models/order", r#"{"order":["local-gpu","vertex-main","local-gpu"]}"#),
        "422 Unprocessable Entity",
        "duplicate_lane",
        Some("local-gpu"),
    );
    assert_refusal(
        http_put(addr, "/api/models/order", r#"{"off":["local-gpu","vertex-main","cli-backup"]}"#),
        "422 Unprocessable Entity",
        "nothing_left_on",
        None,
    );
    let in_file = assert_refusal(
        http_put(addr, "/api/models/order", r#"{"first":"remote-off"}"#),
        "409 Conflict",
        "off_in_file",
        Some("remote-off"),
    );
    assert!(in_file.contains("eva lanes on remote-off") && in_file.contains("restart"), "{in_file}");
    http_post(addr, "/api/preview/model-order", r#"{"fail_storage":true}"#);
    assert_refusal(
        http_put(addr, "/api/models/order", r#"{"first":"vertex-main"}"#),
        "500 Internal Server Error",
        "storage_error",
        None,
    );
    assert_refusal(
        http_request(addr, "DELETE", "/api/models/order", None),
        "500 Internal Server Error",
        "storage_error",
        None,
    );
    http_post(addr, "/api/preview/model-order", r#"{"fail_storage":false}"#);
    assert_eq!(http_get(addr, "/api/models/order").2, before, "a refused change must change nothing");

    // DELETE forgets the owner's choice.
    let (status, _, body) = http_request(addr, "DELETE", "/api/models/order", None);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let order = json_of(&body);
    assert_eq!(order["source"], "config");
    assert!(order["changed_at"].is_null());
    assert_eq!(order_ids(&order), ["local-gpu", "vertex-main", "cli-backup", "remote-off"]);
    let (_, _, body) = http_get(addr, "/api/local/lanes");
    assert_eq!(json_of(&body)["lanes"][0]["id"], "local-gpu");

    // A model whose key is missing is not ready, and does not answer first.
    http_post(addr, "/api/preview/model-order", r#"{"not_ready":{"local-gpu":"The key for this model was not found."}}"#);
    let order = json_of(&http_get(addr, "/api/models/order").2);
    let nr = lane_row(&order, "local-gpu");
    assert_eq!((nr["ready"].as_bool(), nr["not_ready_reason"].as_str()), (Some(false), Some("The key for this model was not found.")));
    assert_eq!(order["answers_first"], "vertex-main");

    // An older Eva: no feature, no route.
    http_post(addr, "/api/preview/model-order", r#"{"feature":false}"#);
    let (_, _, body) = http_get(addr, "/api/health");
    assert!(!body.contains("\"model_order\""), "{body}");
    let (status, _, _) = http_get(addr, "/api/models/order");
    assert_eq!(status, "HTTP/1.1 404 Not Found");
    handle.stop();

    // Every model off in the file: nothing answers first, and none can be used first.
    let handle = spawn_preview_ready(PreviewScenario::ModelFoundNoLane);
    let addr = handle.addr();
    let order = json_of(&http_get(addr, "/api/models/order").2);
    assert!(order["answers_first"].is_null());
    assert_refusal(
        http_put(addr, "/api/models/order", r#"{"first":"local-gpu"}"#),
        "409 Conflict",
        "off_in_file",
        Some("local-gpu"),
    );
    handle.stop();
}

#[test]
fn preview_run_route_first_pick_and_error_codes() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    let route = json_of(&http_get(addr, "/api/workbench/route").2);
    assert_eq!(route["default_profile"], "omp-gemini");
    assert_eq!(route["default_profile_source"], "config");
    assert_eq!(route["can_set_default_profile"], true);
    assert_eq!(route["agy"]["version"], "1.0.0");
    let profiles = route["profiles"].as_array().expect("profiles");
    assert!(profiles.iter().any(|p| p["id"] == "agy-cli" && p["installed"] == true));
    assert!(profiles.iter().any(|p| p["id"] == "codex-cli" && p["installed"] == false));
    assert!(profiles.iter().all(|p| p["label"].as_str().is_some_and(|l| !l.is_empty())));

    // The owner's first pick, then back to the file's value with null and with "".
    let (status, _, body) = http_put(addr, "/api/workbench/route", r#"{"default_profile":"claude-cli"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let route = json_of(&body);
    assert_eq!((route["default_profile"].as_str(), route["default_profile_source"].as_str()), (Some("claude-cli"), Some("owner")));
    assert_eq!(route["policy"], "default", "a first pick alone keeps the policy");
    let route = json_of(&http_put(addr, "/api/workbench/route", r#"{"default_profile":null}"#).2);
    assert_eq!((route["default_profile"].as_str(), route["default_profile_source"].as_str()), (Some("omp-gemini"), Some("config")));
    http_put(addr, "/api/workbench/route", r#"{"default_profile":"claude-cli"}"#);
    let route = json_of(&http_put(addr, "/api/workbench/route", r#"{"default_profile":""}"#).2);
    assert_eq!(route["default_profile_source"], "config");

    // Both together; under agy-only the first pick is kept.
    let route = json_of(&http_put(addr, "/api/workbench/route", r#"{"policy":"agy-only","default_profile":"claude-cli"}"#).2);
    assert_eq!((route["policy"].as_str(), route["default_profile"].as_str()), (Some("agy-only"), Some("claude-cli")));

    // Refusals change nothing.
    let before = http_get(addr, "/api/workbench/route").2;
    assert_refusal(
        http_put(addr, "/api/workbench/route", r#"{"default_profile":"no-such-agent"}"#),
        "422 Unprocessable Entity",
        "unknown_profile",
        None,
    );
    assert_refusal(
        http_put(addr, "/api/workbench/route", r#"{"default_profile":7}"#),
        "422 Unprocessable Entity",
        "unknown_profile",
        None,
    );
    let missing = assert_refusal(
        http_put(addr, "/api/workbench/route", r#"{"policy":"default","default_profile":"codex-cli"}"#),
        "409 Conflict",
        "profile_missing",
        None,
    );
    assert!(missing.starts_with("Codex is not installed"), "{missing}");
    assert_refusal(
        http_put(addr, "/api/workbench/route", r#"{"policy":"everything"}"#),
        "422 Unprocessable Entity",
        "invalid_policy",
        None,
    );
    http_post(addr, "/api/preview/model-order", r#"{"agy_installed":false}"#);
    assert_refusal(
        http_put(addr, "/api/workbench/route", r#"{"policy":"agy-only"}"#),
        "409 Conflict",
        "agy_missing",
        None,
    );
    http_post(addr, "/api/preview/model-order", r#"{"agy_installed":true}"#);
    assert_eq!(http_get(addr, "/api/workbench/route").2, before, "a refused change must change nothing");

    // An older Eva: no first pick fields, and a first pick alone is not a change it knows.
    http_post(addr, "/api/preview/model-order", r#"{"first_pick_feature":false}"#);
    let route = json_of(&http_get(addr, "/api/workbench/route").2);
    assert!(route.get("can_set_default_profile").is_none() && route.get("default_profile_source").is_none());
    assert_refusal(
        http_put(addr, "/api/workbench/route", r#"{"default_profile":"claude-cli"}"#),
        "422 Unprocessable Entity",
        "invalid_policy",
        None,
    );
    handle.stop();
}

#[test]
fn settings_show_the_models_of_the_file_and_change_the_first_pick_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping model order browser test: no headless browser installed");
        return;
    };

    let driver = r##"
    const P = () => document.getElementById("settings-models-order-panel");
    const rowIds = () =>
      Array.from(document.querySelectorAll("#settings-models-order-panel [data-order-row]")).map((li) => li.dataset.orderRow);
    const row = (id) => document.querySelector('#settings-models-order-panel [data-order-row="' + id + '"]');
    const text = (id) => (document.getElementById(id)?.textContent || "").replace(/\s+/g, " ").trim();
    const serverRoute = async () => (await fetch("/api/workbench/route")).json();
    const preview = (body) =>
      fetch("/api/preview/model-order", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
    function press(node, what) {
      if (!node) {
        issues.push("missing control: " + what);
        return;
      }
      node.focus();
      node.click();
    }
    function noOverflow(step) {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(step + ": page wider than the window: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
      }
    }

    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Work level");
    document.getElementById("settings-cat-models")?.click();
    await waitForState(() => P() && !P().hidden && rowIds().length === 4, "models panel at Work");
    await waitForState(() => (row("vertex-main")?.textContent || "").includes("Needs a sign-in"), "reachability from lanes");

    // What each model is for and how it does. What answers first is decided in Models alone.
    if (P().querySelector("[data-order-action], #settings-models-reset") || /Answers first/.test(P().textContent)) issues.push("a second place for the order");
    if (P().querySelector('a[href="#/models"]')?.textContent !== "Models") issues.push("no way to the place that decides");
    if (!(row("remote-off")?.textContent || "").includes("Off in the file")) issues.push("off in the file not shown");
    if (/\blanes?\b/i.test(P().innerText.replace(/eva lanes on \S+/g, ""))) issues.push("panel says lane: " + P().innerText);
    noOverflow("models panel");

    // Eva's first pick.
    // 6. Eva's first pick.
    const pick = (id) => document.querySelector('#settings-agents [data-pick-id="' + id + '"]');
    await waitForState(() => pick("omp-gemini"), "agents listed");
    if (pick("omp-gemini").getAttribute("aria-checked") !== "true" || !pick("omp-gemini").textContent.includes("First pick")) {
      issues.push("the file's first pick must be checked");
    }
    if (pick("codex-cli")?.getAttribute("aria-disabled") !== "true" || !pick("codex-cli").textContent.includes("Not installed")) {
      issues.push("an agent that is not installed cannot be picked");
    }
    if (!(pick("agy-cli")?.textContent || "").includes("Version 1.0.0")) issues.push("Antigravity version missing");
    if (!text("settings-agents").includes("5 of 7 installed")) issues.push("installed count missing: " + text("settings-agents"));
    if (document.getElementById("settings-first-pick-file")) issues.push("no file choice while the file's value is used");
    press(pick("claude-cli"), "pick Claude");
    await waitForState(() => pick("claude-cli")?.getAttribute("aria-checked") === "true" && document.getElementById("settings-first-pick-file"), "Claude picked");
    if (!text("settings-route-status").includes("Saved: Eva’s first pick is Claude subscription.")) issues.push("saved line: " + text("settings-route-status"));
    if (document.activeElement?.dataset.pickId !== "claude-cli") issues.push("focus must stay on the picked agent");
    if ((await serverRoute()).default_profile !== "claude-cli") issues.push("server first pick not changed");
    pick("codex-cli").click();
    press(document.getElementById("settings-first-pick-file"), "use the file's first pick");
    await waitForState(() => pick("omp-gemini")?.getAttribute("aria-checked") === "true" && !document.getElementById("settings-first-pick-file"), "back to the file's pick");
    if ((await serverRoute()).default_profile_source !== "config") issues.push("server first pick not back to the file");

    // Under Antigravity only the first pick is kept but not used; a refusal shows the server's sentence.
    press(document.querySelector('[data-route-choice="agy-only"]'), "Antigravity only");
    await waitForState(() => text("settings-first-pick-intro").includes("not used while Antigravity only is on"), "first pick not used");
    if (!(pick("omp-gemini")?.textContent || "").includes("First pick, not used now")) issues.push("first pick must say not used now");
    press(document.querySelector('[data-route-choice="default"]'), "Eva chooses");
    await waitForState(() => document.querySelector('[data-route-choice="default"]')?.getAttribute("aria-checked") === "true" && !text("settings-route-status").includes("Saving"), "back to Eva chooses");
    await preview({ agy_installed: false });
    press(document.querySelector('[data-route-choice="agy-only"]'), "Antigravity only without agy");
    await waitForState(() => document.getElementById("settings-route-error"), "agy_missing shown");
    if (!text("settings-route-error").includes("Antigravity (agy) is not installed on the server, so runs cannot be limited to it.")) {
      issues.push("agy_missing sentence: " + text("settings-route-error"));
    }
    await preview({ agy_installed: true });
    noOverflow("route panel");

    // Hidden at Chat, shown at Work.
    document.querySelector('button[data-level-choice="chat"]').click();
    await waitForState(() => document.documentElement.dataset.level === "chat", "Chat level");
    if (!P().hidden || !document.getElementById("settings-run-route-panel").hidden) issues.push("both panels must be hidden at Chat");
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work" && !P().hidden, "Work level again");

    // A model that is not ready says why.
    await preview({ not_ready: { "local-gpu": "The key for this model was not found." } });
    window.location.hash = "#/models";
    await waitForState(() => document.getElementById("models-defaults"), "Models opened");
    window.location.hash = "#/settings";
    await waitForState(() => (row("local-gpu")?.textContent || "").includes("Not ready: The key for this model was not found."), "not ready shown");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/model-order.js",
        driver,
        "model-order-result",
        &[("1280,800", false), ("360,800", true)],
        20000,
    );
}

#[test]
fn model_order_panel_stays_read_only_against_an_older_eva_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping older-Eva model order test: no headless browser installed");
        return;
    };

    let driver = r##"
    if (!sessionStorage.getItem("order-feature-off")) {
      sessionStorage.setItem("order-feature-off", "1");
      await fetch("/api/preview/model-order", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ feature: false, first_pick_feature: false }),
      });
      window.location.reload();
      await new Promise(() => {});
    }
    sessionStorage.removeItem("order-feature-off");
    await waitForState(() => document.getElementById("settings-level-panel"), "Settings loaded");
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Work level");
    const panel = await waitForState(() => {
      const p = document.getElementById("settings-models-order-panel");
      return p && !p.hidden && p.querySelectorAll("details.lane-row").length === 4 ? p : null;
    }, "read-only models panel");
    if (panel) {
      if (panel.dataset.orderChangeable) issues.push("an older Eva must get the read-only panel");
      if (panel.querySelector("[data-order-action], #settings-models-reset")) issues.push("no order buttons against an older Eva");
      const fixed = (document.getElementById("settings-models-order-fixed")?.textContent || "");
      if (!fixed.includes("cannot change the order while it runs") || !fixed.includes("eva lanes move")) {
        issues.push("quiet line missing: " + fixed);
      }
      if (!panel.textContent.includes("moves down the list")) issues.push("read-only intro missing");
    }
    await waitForState(() => document.querySelector("#settings-agents [data-agent-id]"), "agents listed read-only");
    if (document.querySelector("[data-pick-id], #settings-first-pick-file")) issues.push("no first pick controls against an older Eva");
    if (!(document.getElementById("settings-agents")?.textContent || "").includes("Eva’s first pick is Gemini on Vertex.")) {
      issues.push("read-only first pick line missing");
    }
    window.location.hash = "#/models";
    await waitForState(() => document.querySelector(".models-accounts .model-account-row"), "Models loaded");
    if (document.querySelector(".models-order-row")) issues.push("no order to change when the order cannot change");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/model-order-older.js",
        driver,
        "model-order-older-result",
        &[("1280,800", false)],
        8000,
    );
}

/// Pictures of the two Settings panels (light and dark, phone and desktop) for a person to look at.
/// Does nothing unless `EVA_WEB_SHOTS_DIR` names a folder to write them to.
#[test]
fn model_order_and_route_panel_pictures_when_asked() {
    let Ok(dir) = std::env::var("EVA_WEB_SHOTS_DIR") else {
        return;
    };
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping panel pictures: no headless browser installed");
        return;
    };
    std::fs::create_dir_all(&dir).expect("create pictures folder");
    let mut session = launch_cdp_session(browser_bin);
    for (name, width, height, dark) in [
        ("desktop-light", 1280u32, 1700u32, false),
        ("desktop-dark", 1280, 1700, true),
        ("phone-light", 360, 2600, false),
        ("phone-dark", 360, 2600, true),
    ] {
        let handle = spawn_preview_ready(PreviewScenario::Default);
        let addr = handle.addr();
        // A changed state shows every kind of row: first, left out, off in the file, a first pick.
        http_put(addr, "/api/models/order", r#"{"first":"vertex-main","off":["cli-backup"]}"#);
        http_put(addr, "/api/workbench/route", r#"{"default_profile":"claude-cli"}"#);
        let url = format!("http://{addr}/#/settings");
        session
            .open_and_wait(
                &url,
                width,
                height,
                dark,
                r#"Boolean(document.getElementById("settings-level-panel"))"#,
                "settings for pictures",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("settings opened");
        let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
        session
            .eval_promise(
                r##"(async () => {
                    document.querySelector('button[data-level-choice="work"]').click();
                    const ready = () => document.querySelector("#settings-models-order-panel [data-order-row]")
                      && document.querySelector("#settings-agents [data-pick-id]")
                      && (document.querySelector('#settings-models-order-panel [data-order-row="vertex-main"]')?.textContent || "").includes("Needs a sign-in");
                    for (let i = 0; i < 200 && !ready(); i++) await new Promise((r) => setTimeout(r, 25));
                    return Boolean(ready());
                })()"##,
                deadline,
                "panels for pictures",
            )
            .expect("panels ready");
        for panel in ["settings-run-route-panel", "settings-models-order-panel"] {
            let rect = session
                .eval_promise(
                    &format!(
                        r#"(async () => {{
                            const p = document.getElementById("{panel}");
                            p.scrollIntoView({{ block: "start" }});
                            await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
                            const b = p.getBoundingClientRect();
                            return {{ x: Math.max(0, b.left - 8), y: Math.max(0, b.top - 8), width: b.width + 16, height: Math.min(b.height + 16, window.innerHeight - Math.max(0, b.top - 8)) }};
                        }})()"#
                    ),
                    deadline,
                    "panel position",
                )
                .expect("panel position");
            let shot = session
                .send_command(
                    "Page.captureScreenshot",
                    serde_json::json!({ "format": "png", "clip": {
                        "x": rect["x"], "y": rect["y"], "width": rect["width"], "height": rect["height"], "scale": 1
                    } }),
                    deadline,
                    "panel picture",
                )
                .expect("panel picture");
            let png = eva_web::headless::decode_base64(shot["data"].as_str().unwrap_or("")).expect("png data");
            let file = Path::new(&dir).join(format!("{panel}-{name}.png"));
            std::fs::write(&file, png).expect("write picture");
            eprintln!("wrote {}", file.display());
        }
        handle.stop();
    }
    drop(session);
}

fn web_text(path: &str) -> String {
    let asset = eva_web::asset(path).unwrap_or_else(|| panic!("{path} must be embedded"));
    std::str::from_utf8(asset.bytes).expect("web file is UTF-8").to_string()
}

/// The "New run" form and the reply box: labelled controls, plain words, the daemon's routes, and
/// no agent or folder written into the page.
#[test]
fn new_run_form_and_reply_box_use_daemon_routes_labels_and_plain_words() {
    let view = web_text("ui/view-runs.js");
    let app = web_text("ui/app.js");
    let api = web_text("ui/api.js");
    let css = web_text("css/runs.css");

    for forbidden in ["innerHTML", "outerHTML", "insertAdjacentHTML", "document.write"] {
        assert!(!view.contains(forbidden), "ui/view-runs.js must not use {forbidden}");
    }

    // The words a person reads.
    for words in [
        "New run",
        "Folder on the server",
        "Folder inside it (optional)",
        "What should the agent do?",
        "Look into it and ask me first",
        "Make the change",
        "Start run",
        "Your reply",
        "Reply and do it",
        "Yes, do it",
        "Write a reply",
        "Plan and questions",
        "[workbench] run_folders in eva.toml",
    ] {
        assert!(view.contains(words), "ui/view-runs.js must say {words:?}");
    }
    // The two choices start these workflows, and nothing else is offered.
    assert!(view.contains(r#"id: "explain-loop""#) && view.contains(r#"id: "sdlc""#));
    assert!(!view.contains(r#""direct""#), "the form offers two choices only");

    // Every control has a visible label tied to it, or sits in a fieldset with a legend.
    for id in ["new-run-folder", "new-run-subfolder", "new-run-task", "new-run-agent", "run-reply-text"] {
        assert!(view.contains(&format!(r#"id: "{id}""#)), "control {id} missing");
        assert!(view.contains(&format!(r#"attrs: {{ for: "{id}" }}"#)), "label for {id} missing");
    }
    assert!(view.contains(r#""fieldset""#) && view.contains(r#"el("legend""#), "the two choices need a fieldset with a legend");
    assert!(view.contains(r#"type: "radio""#) && view.contains(r#"name: "new-run-mode""#));
    assert!(view.contains(r#""aria-invalid": "true""#) && view.contains("aria-describedby"));

    // The agent and the folders come from the run route; none is written into the page.
    for id in ["omp-gemini", "omp-claude", "omp-codex", "claude-cli", "codex-cli", "agy-cli", "/home/"] {
        assert!(!view.contains(id), "ui/view-runs.js must not name {id}: the run route lists agents and folders");
    }
    assert!(view.contains("route.run_folders") && view.contains("route.run_profile") && view.contains("route.profiles"));

    // The daemon's routes, with the assistant whose permission is checked.
    assert!(api.contains(r#"request("/api/wb/launch""#) && api.contains("dot_id: dotId, repo, profile, workflow, task"));
    assert!(api.contains(r#""/reply""#) && api.contains("execute: Boolean(execute)"));
    assert!(app.contains(r#"const RUNS_DOT_ID = "eva";"#), "the form and the reply box act as the assistant the web app talks to");
    assert!(app.contains("dotId: RUNS_DOT_ID"));
    // Shown only when the daemon says it can do it.
    assert!(app.contains(r#"healthHasFeature("run_start")"#) && app.contains(r#"healthHasFeature("run_reply")"#));
    // A refusal shows the daemon's own sentence.
    assert!(app.contains(r#"serverSentence(err, "Could not start the run.")"#));
    assert!(app.contains(r#"serverSentence(err, "Could not send your reply.")"#));

    // Phone layout: long paths wrap, and the form has its own rules in the Runs stylesheet.
    assert!(css.contains(".new-run-path") && css.contains("overflow-wrap: anywhere"));
    assert!(css.contains(".new-run-mode") && css.contains(".run-reply-confirm"));
}

#[test]
fn preview_starts_runs_in_allowed_folders_and_takes_replies() {
    const WAITING: &str = "run-20261203-150000-c3d4";
    const RUNNING: &str = "run-20261203-160000-a1b2";
    const LIMIT: &str = "Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml.";
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    // What the form reads.
    let health = json_of(&http_get(addr, "/api/health").2);
    let features: Vec<&str> = health["features"].as_array().expect("features").iter().filter_map(Value::as_str).collect();
    assert!(features.contains(&"run_start") && features.contains(&"run_reply"), "{features:?}");
    let route = json_of(&http_get(addr, "/api/workbench/route").2);
    assert_eq!(route["run_profile"], "omp-gemini");
    let folders: Vec<(&str, &str, &str)> = route["run_folders"]
        .as_array()
        .expect("run_folders")
        .iter()
        .map(|f| (f["kind"].as_str().unwrap_or(""), f["path"].as_str().unwrap_or(""), f["name"].as_str().unwrap_or("")))
        .collect();
    assert_eq!(
        folders,
        [
            ("default", "/home/user/demo-repo", "demo-repo"),
            ("scratch", "/home/user/eva-scratch", "eva-scratch"),
            ("listed", "/home/user/work", "work"),
            ("project", "/home/user/web-app", "web-app"),
        ]
    );
    assert!(route["run_folders"].as_array().unwrap().iter().all(|f| f["exists"] == true));

    // The launch: the assistant's capability, then the folder limit.
    let launch = |dot: &str, repo: &str, workflow: &str, profile: &str, task: &str| {
        http_post(
            addr,
            "/api/wb/launch",
            &serde_json::json!({ "dot_id": dot, "repo": repo, "profile": profile, "workflow": workflow, "task": task }).to_string(),
        )
    };
    let before = json_of(&http_get(addr, "/api/runs?scope=all&limit=100").2)["runs"].as_array().expect("runs").len();
    let sentence = assert_refusal(launch("scout", "/home/user/demo-repo", "sdlc", "omp-gemini", "x"), "403 Forbidden", "policy_denied", None);
    assert_eq!(sentence, "This assistant can only look up information and cannot make changes or start tasks.");
    assert_eq!(launch("nobody", "/home/user/demo-repo", "sdlc", "omp-gemini", "x").0, "HTTP/1.1 404 Not Found");
    for outside in ["/home/user/secret", "/home/user/work-private", "/home/user/work/../secret", "/"] {
        let sentence = assert_refusal(launch("eva", outside, "sdlc", "omp-gemini", "x"), "403 Forbidden", "folder_not_allowed", None);
        assert!(sentence.starts_with(LIMIT) && sentence.ends_with("to that list and restart Eva, or add it as a project."), "{sentence}");
    }
    assert_refusal(launch("eva", "  ", "sdlc", "omp-gemini", "x"), "422 Unprocessable Entity", "folder_missing", None);
    assert_eq!(json_of(&http_get(addr, "/api/runs?scope=all&limit=100").2)["runs"].as_array().unwrap().len(), before, "a refused launch starts nothing");

    let (status, _, body) = launch("eva", "/home/user/work/services/api", "sdlc", "claude-cli", "Fix the login test\nIt fails on the second try.");
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let started = json_of(&body);
    assert_eq!(started["ok"], true);
    assert!(started["output"].as_str().is_some_and(|o| o.contains("workflow=sdlc") && o.contains("profile=claude-cli")), "{body}");
    let runs = json_of(&http_get(addr, "/api/runs?scope=all&limit=100").2);
    let first = &runs["runs"][0];
    assert_eq!(
        (first["title"].as_str(), first["repo"].as_str(), first["workflow"].as_str(), first["profile"].as_str(), first["state"].as_str()),
        (Some("Fix the login test"), Some("api"), Some("sdlc"), Some("claude-cli"), Some("running"))
    );
    assert!(first.get("task").is_none(), "the list leaves the task text to the detail");
    let id = first["id"].as_str().expect("id").to_string();
    let detail = json_of(&http_get(addr, &format!("/api/runs/{id}")).2);
    assert_eq!(detail["run"]["task"]["text"], "Fix the login test\nIt fails on the second try.");

    // The scratch word, and Antigravity only: the run uses agy-cli whatever was asked.
    assert_eq!(launch("forge", "scratch", "explain-loop", "omp-gemini", "Draw a lamp").0, "HTTP/1.1 200 OK");
    http_put(addr, "/api/workbench/route", r#"{"policy":"agy-only"}"#);
    assert_eq!(json_of(&http_get(addr, "/api/workbench/route").2)["run_profile"], "agy-cli");
    assert_eq!(launch("eva", "/home/user/demo-repo", "explain-loop", "omp-claude", "Third task").0, "HTTP/1.1 200 OK");
    let runs = json_of(&http_get(addr, "/api/runs?scope=all&limit=100").2);
    assert_eq!((runs["runs"][0]["title"].as_str(), runs["runs"][0]["profile"].as_str()), (Some("Third task"), Some("agy-cli")));
    assert_eq!((runs["runs"][1]["repo"].as_str(), runs["runs"][1]["workflow"].as_str()), (Some("eva-scratch"), Some("explain-loop")));
    assert_eq!(runs["runs"].as_array().unwrap().len(), before + 3);

    // The reply: only a run that waits takes one.
    let reply = |id: &str, body: &str| http_post(addr, &format!("/api/runs/{id}/reply"), body);
    assert_refusal(reply("run-20261203-000000-zzzz", r#"{"text":"hello"}"#), "404 Not Found", "not_found", None);
    assert_refusal(reply(WAITING, r#"{"text":"  "}"#), "422 Unprocessable Entity", "empty_reply", None);
    let sentence = assert_refusal(reply(RUNNING, r#"{"text":"hello"}"#), "409 Conflict", "not_waiting", None);
    assert_eq!(sentence, "This run is still working and is not waiting for an answer, so Eva did not send your reply.");
    assert_refusal(reply("run-20261203-120550-6724", r#"{"text":"more"}"#), "409 Conflict", "not_waiting", None);
    let waiting = json_of(&http_get(addr, &format!("/api/runs/{WAITING}")).2);
    assert_eq!(waiting["run"]["state"], "waiting");
    assert!(waiting["run"]["plan"]["text"].as_str().is_some_and(|t| t.contains("Questions")), "a waiting run shows what it asks");
    assert!(json_of(&http_get(addr, "/api/runs?scope=all&limit=100").2)["runs"].as_array().unwrap().iter().all(|r| r.get("plan").is_none()), "the list leaves the plan to the detail");

    let (status, _, body) = reply(WAITING, r#"{"text":"-x keep the old key names","execute":false,"dot_id":"eva"}"#);
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let answered = json_of(&body);
    assert_eq!((answered["ok"].as_bool(), answered["run_id"].as_str(), answered["execute"].as_bool()), (Some(true), Some(WAITING), Some(false)));
    let run = json_of(&http_get(addr, &format!("/api/runs/{WAITING}")).2);
    assert_eq!((run["run"]["state"].as_str(), run["run"]["needs"].is_null(), run["run"]["plan"].is_null()), (Some("running"), true, true));
    assert_eq!(run["run"]["live"]["line"], "Reading your reply");
    // It is working again, so a second reply is refused.
    assert_refusal(reply(WAITING, r#"{"text":"and one more thing","execute":true}"#), "409 Conflict", "not_waiting", None);
    handle.stop();
}

#[test]
fn new_run_form_and_reply_box_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping New run browser test: no headless browser installed");
        return;
    };

    let driver = r##"
    const WAITING = "run-20261203-150000-c3d4";
    const byId = (id) => document.getElementById(id);
    const text = (id) => (byId(id)?.textContent || "").replace(/\s+/g, " ").trim();
    const focusId = () => (document.activeElement && document.activeElement.id) || "";
    const phone = window.innerWidth < 600;

    // What the page sends, and two ways to make the server refuse.
    const sent = [];
    let runListReads = 0;
    let forceRepo = "";
    let forceReplyRun = "";
    let delivery = "";
    const realTimer = window.setTimeout.bind(window);
    window.setTimeout = (fn, ms, ...args) =>
      realTimer(fn, delivery === "timeout" && ms === 45000 ? 1 : ms, ...args);
    let revisedQuestion = "";
    const origFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
      let url = typeof input === "string" ? input : input.url;
      const method = (init && init.method) || "GET";
      if (method === "GET" && url.startsWith("/api/runs?")) runListReads += 1;
      if (revisedQuestion && method === "GET" && url === "/api/runs/" + WAITING) {
        return origFetch(input, init).then(r => r.json()).then(data => {
          // A different plan can arrive in the same clock tick.
          if (data.run.plan) {
            data.run.plan.text = revisedQuestion;
            if (phone) data.run.reply_revision = "b".repeat(64);
          }
          return Response.json(data);
        });
      }
      if (method === "POST" && (url === "/api/wb/launch" || url.endsWith("/reply"))) {
        let body = JSON.parse(init.body);
        sent.push({ url, body });
        if (forceRepo && url === "/api/wb/launch") {
          body = { ...body, repo: forceRepo };
          init = { ...init, body: JSON.stringify(body) };
        }
        if (forceReplyRun && url.endsWith("/reply")) url = "/api/runs/" + forceReplyRun + "/reply";
        if (delivery && url.endsWith("/reply")) {
          if (delivery === "timeout") {
            if (!init.signal) issues.push("reply request has no deadline");
            return new Promise((_, reject) => {
              const abort = () => reject(new DOMException("Timed out", "AbortError"));
              if (!init.signal || init.signal.aborted) abort();
              else init.signal.addEventListener("abort", abort, { once: true });
            });
          }
          if (delivery === "network") return Promise.reject(new TypeError("disconnected"));
          if (delivery === "wrong") return Promise.resolve(Response.json({ ok: true, run_id: "other", execute: body.execute }));
          return Promise.resolve(Response.json({ code: "reply_unconfirmed", error: "Receipt lost." }, { status: 503 }));
        }
        return origFetch(url, init);
      }
      return origFetch(input, init);
    };

    function type(node, value) {
      node.focus();
      node.value = value;
      node.dispatchEvent(new Event("input", { bubbles: true }));
    }
    function choose(node, value) {
      node.focus();
      node.value = value;
      node.dispatchEvent(new Event("change", { bubbles: true }));
    }
    function press(id) {
      const node = byId(id);
      if (!node) {
        issues.push("missing control: " + id);
        return;
      }
      node.focus();
      node.click();
    }
    function noOverflow(step) {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(step + ": page wider than the window: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
      }
      for (const id of ["new-run-panel", "run-reply-panel"]) {
        const box = byId(id);
        if (box && box.getBoundingClientRect().right > window.innerWidth + 1) issues.push(step + ": " + id + " runs past the window");
      }
    }
    function labelled(id) {
      const label = document.querySelector('label[for="' + id + '"]');
      if (!label || !label.textContent.trim()) issues.push("no visible label for " + id);
    }

    await waitForState(() => byId("settings-level-panel"), "Settings loaded");
    document.querySelector('button[data-level-choice="work"]').click();
    await waitForState(() => document.documentElement.dataset.level === "work", "Work level");
    window.location.hash = "#/runs";
    const openBtn = await waitForState(() => byId("new-run-open"), "New run button");
    await waitForState(() => document.querySelector(".run-row"), "runs listed");
    if (!openBtn || openBtn.tagName !== "BUTTON" || openBtn.textContent !== "New run") issues.push("New run must be a button");
    if (byId("new-run-panel")) issues.push("the form must be closed at first");
    const rowsBefore = document.querySelectorAll(".run-row").length;
    const route = await (await origFetch("/api/workbench/route")).json();

    // 1. Open: the first field takes focus, the choices come from the run route.
    press("new-run-open");
    await waitForState(() => byId("new-run-folder") && focusId() === "new-run-folder", "form open with focus on the folder");
    if (byId("new-run-open")) issues.push("the New run button hides while the form is open");
    for (const id of ["new-run-folder", "new-run-subfolder", "new-run-task", "new-run-agent"]) labelled(id);
    const folder = byId("new-run-folder");
    const folderValues = Array.from(folder.options).map((o) => o.value);
    if (folderValues.join("|") !== route.run_folders.map((f) => f.path).join("|")) issues.push("folder choices: " + folderValues);
    if (folder.value !== "/home/user/demo-repo" || !folder.selectedOptions[0].textContent.includes("your main project")) issues.push("default folder must be chosen first");
    if (!folder.options[1].textContent.includes("scratch folder")) issues.push("scratch folder must say what it is");
    if (text("new-run-where") !== "/home/user/demo-repo") issues.push("where line: " + text("new-run-where"));
    const agent = byId("new-run-agent");
    if (agent.value !== route.run_profile) issues.push("agent must default to the route's pick " + route.run_profile + ", is " + agent.value);
    if (!agent.selectedOptions[0].textContent.includes("first pick")) issues.push("the pick must be marked");
    const wantAgents = route.profiles.filter((p) => p.installed && p.allowed).map((p) => p.id).join("|");
    if (Array.from(agent.options).map((o) => o.value).join("|") !== wantAgents) issues.push("agents offered: " + Array.from(agent.options).map((o) => o.value));
    const radios = Array.from(document.querySelectorAll('input[type="radio"][name="new-run-mode"]'));
    if (radios.length !== 2 || !byId("new-run-mode-explain-loop").checked) issues.push("Look into it and ask me first must be the default");
    const legend = document.querySelector("#new-run-panel fieldset legend");
    if (!legend || legend.textContent !== "What should the agent do?") issues.push("the two choices need a legend");
    const modeWords = Array.from(document.querySelectorAll(".new-run-mode-label")).map((n) => n.textContent).join("|");
    if (modeWords !== "Look into it and ask me first|Make the change") issues.push("choice words: " + modeWords);
    if (/\b(sdlc|explain-loop|workflow|profile)\b/i.test(byId("new-run-panel").innerText)) issues.push("the form shows an internal word: " + byId("new-run-panel").innerText);
    noOverflow("form open");

    // 2. Nothing is sent without a task, or with a path that leaves the folder.
    press("new-run-start");
    await waitForState(() => byId("new-run-task-error"), "task error");
    if (text("new-run-task-error") !== "Say what you want done first.") issues.push("task error: " + text("new-run-task-error"));
    if (focusId() !== "new-run-task" || byId("new-run-task").getAttribute("aria-invalid") !== "true") issues.push("focus must go to the task, marked invalid");
    type(byId("new-run-task"), "Find out why the login test fails");
    type(byId("new-run-subfolder"), "../secret");
    if (text("new-run-where") !== "/home/user/demo-repo") issues.push("a path with .. must not show as the place: " + text("new-run-where"));
    press("new-run-start");
    await waitForState(() => byId("new-run-subfolder-error"), "folder path error");
    if (!text("new-run-subfolder-error").includes("leaves the chosen folder")) issues.push("path error: " + text("new-run-subfolder-error"));
    if (focusId() !== "new-run-subfolder") issues.push("focus must go to the path");
    if (byId("new-run-task").value !== "Find out why the login test fails") issues.push("the task text must be kept");
    if (sent.length) issues.push("nothing may be sent before the form is right");

    // 3. Choices are kept, and fresh data in the background does not redraw the form in use.
    choose(byId("new-run-folder"), "/home/user/work");
    type(byId("new-run-subfolder"), "services/api");
    if (text("new-run-where") !== "/home/user/work/services/api") issues.push("where line after choosing: " + text("new-run-where"));
    byId("new-run-mode-sdlc").focus();
    byId("new-run-mode-sdlc").click();
    choose(byId("new-run-agent"), "claude-cli");
    const taskBox = byId("new-run-task");
    type(taskBox, "Fix the login test");
    taskBox.setSelectionRange(3, 3);
    const readsBefore = runListReads;
    await waitForState(() => runListReads > readsBefore, "a background read of the run list", 20000);
    await new Promise((r) => setTimeout(r, 150));
    if (byId("new-run-task") !== taskBox || focusId() !== "new-run-task") issues.push("the form was redrawn or lost focus while in use");
    if (taskBox.value !== "Fix the login test" || taskBox.selectionStart !== 3) issues.push("typed text or caret lost");
    if (byId("new-run-folder").value !== "/home/user/work" || !byId("new-run-mode-sdlc").checked || byId("new-run-agent").value !== "claude-cli") {
      issues.push("choices lost");
    }

    // 4. The server refuses: its own sentence is shown, the form stays filled in.
    forceRepo = "/home/user/secret";
    press("new-run-start");
    await waitForState(() => byId("new-run-error"), "server refusal shown");
    forceRepo = "";
    if (!text("new-run-error").includes("Eva starts runs only in her default folder, the scratch folder, the folders of projects that are switched on, and the folders listed under `[workbench] run_folders` in eva.toml. Add /home/user/secret to that list and restart Eva, or add it as a project.")) {
      issues.push("refusal sentence: " + text("new-run-error"));
    }
    if (!byId("new-run-error").querySelector('[role="alert"]')) issues.push("a refusal must be announced");
    if (focusId() !== "new-run-start") issues.push("focus after a refusal: " + focusId());
    if (byId("new-run-task").value !== "Fix the login test" || byId("new-run-subfolder").value !== "services/api") issues.push("the form must stay filled in after a refusal");
    noOverflow("refusal");

    // 5. Start: the launch route gets the folder, the agent, the choice and the task, as Eva.
    sent.length = 0;
    press("new-run-start");
    await waitForState(() => byId("new-run-notice") && !byId("new-run-panel"), "run started");
    const want = { dot_id: "eva", repo: "/home/user/work/services/api", profile: "claude-cli", workflow: "sdlc", task: "Fix the login test" };
    if (sent.length !== 1 || sent[0].url !== "/api/wb/launch" || JSON.stringify(sent[0].body) !== JSON.stringify(want)) {
      issues.push("launch body: " + JSON.stringify(sent));
    }
    if (!text("new-run-notice").includes("Eva started the run in work.")) issues.push("started notice: " + text("new-run-notice"));
    if (focusId() !== "new-run-open") issues.push("focus after starting: " + focusId());
    await waitForState(() => document.querySelectorAll(".run-row").length === rowsBefore + 1, "the new run is listed");
    if (document.querySelector(".run-row-title")?.textContent !== "Fix the login test") issues.push("the new run must be first in the list");

    // 6. Again, with the defaults left alone except the scratch folder; Cancel closes without sending.
    press("new-run-open");
    await waitForState(() => byId("new-run-folder"), "form open again");
    if (byId("new-run-task").value !== "" || byId("new-run-subfolder").value !== "") issues.push("a new form starts with an empty task");
    choose(byId("new-run-folder"), "/home/user/eva-scratch");
    byId("new-run-mode-explain-loop").focus();
    byId("new-run-mode-explain-loop").click();
    type(byId("new-run-task"), "Draw a lamp");
    sent.length = 0;
    press("new-run-start");
    await waitForState(() => byId("new-run-notice") && !byId("new-run-panel"), "second run started");
    if (sent.length !== 1 || sent[0].body.repo !== "scratch" || sent[0].body.workflow !== "explain-loop" || sent[0].body.task !== "Draw a lamp") {
      issues.push("scratch launch body: " + JSON.stringify(sent));
    }
    press("new-run-open");
    await waitForState(() => byId("new-run-cancel") && byId("new-run-folder"), "form open a third time");
    sent.length = 0;
    press("new-run-cancel");
    await waitForState(() => !byId("new-run-panel") && focusId() === "new-run-open", "Cancel closes and returns focus");
    if (sent.length) issues.push("Cancel must send nothing");

    // 7. A waiting run has a reply box; a finished run has none.
    window.location.hash = "#/runs/run-20261203-120550-6724";
    await waitForState(() => document.querySelector(".detail-chips") && window.location.hash.endsWith("6724"), "finished run open");
    if (byId("run-reply-panel")) issues.push("a finished run must not have a reply box");
    window.location.hash = "#/runs/" + WAITING;
    await waitForState(() => byId("run-reply-text"), "reply box on the waiting run");
    labelled("run-reply-text");
    if (text("run-reply-send") !== "Reply" || text("run-reply-do") !== "Reply and do it") issues.push("reply buttons: " + text("run-reply-send") + " / " + text("run-reply-do"));
    // What the run asks is on the page, right above the box it is answered in.
    const planPanel = byId("run-plan-panel");
    if (!planPanel || !planPanel.textContent.includes("Should the old darkMode key be kept")) issues.push("the plan and its questions must be shown: " + (planPanel ? planPanel.textContent : "no panel"));
    if (planPanel && !planPanel.querySelector("ol li, ul li")) issues.push("the plan must be laid out as written (lists)");
    if (planPanel && !(planPanel.compareDocumentPosition(byId("run-reply-panel")) & Node.DOCUMENT_POSITION_FOLLOWING)) issues.push("the reply box must come after the plan");
    press("run-reply-jump");
    if (focusId() !== "run-reply-text") issues.push("Write a reply must put focus in the box");
    noOverflow("reply box");

    // 8. Nothing is sent empty; "Reply and do it" asks first and can be taken back.
    sent.length = 0;
    press("run-reply-send");
    await waitForState(() => byId("run-reply-text-error"), "empty reply error");
    if (text("run-reply-text-error") !== "Write your reply first." || focusId() !== "run-reply-text") issues.push("empty reply handling");
    type(byId("run-reply-text"), "-x keep the old key names");
    press("run-reply-do");
    await waitForState(() => byId("run-reply-confirm") && focusId() === "run-reply-confirm", "asked before doing it");
    if (!text("run-reply-confirm-text").includes("make the changes")) issues.push("confirmation words: " + text("run-reply-confirm-text"));
    if (byId("run-reply-send") || byId("run-reply-do")) issues.push("while asking, only Yes and Cancel show");
    noOverflow("confirmation");
    press("run-reply-cancel");
    await waitForState(() => !byId("run-reply-confirm") && focusId() === "run-reply-do", "taken back");
    if (byId("run-reply-text").value !== "-x keep the old key names") issues.push("the reply text must be kept");
    if (sent.length) issues.push("nothing may be sent before a choice is made");

    press("run-reply-do");
    await waitForState(() => byId("run-reply-confirm"), "confirm the original plan");
    const obsolete = byId("run-reply-confirm");
    revisedQuestion = "Keep the old theme for existing users?";
    press("refresh-btn");
    // Keep focus inside the panel, as during an automatic refresh.
    obsolete.focus();
    await waitForState(() => text("run-plan-panel").includes(revisedQuestion), "updated plan while confirming");
    if (byId("run-reply-confirm") || !byId("run-reply-note")) issues.push("changed plan kept confirmation");
    if (byId("run-reply-text").value !== "-x keep the old key names") issues.push("lost draft on revised plan");
    obsolete.click();
    if (sent.length) issues.push("an old confirmation sent the revised plan");
    if (!text("run-reply-hint").includes("may continue")) issues.push("reply hint hid the possibility of changes");

    // 9. The server refuses: its sentence is shown and the text is kept.
    forceReplyRun = "run-20261203-000000-zzzz";
    press("run-reply-send");
    await waitForState(() => byId("run-reply-error"), "reply refusal shown");
    forceReplyRun = "";
    if (!text("run-reply-error").includes("There is no run with that id.")) issues.push("reply refusal: " + text("run-reply-error"));
    if (focusId() !== "run-reply-send" || byId("run-reply-text").value !== "-x keep the old key names") issues.push("after a refusal the text and focus stay");

    // Neither a lost receipt nor a stale confirmation should cause another POST.
    for (delivery of ["unknown", "network", "wrong", "timeout"]) {
      sent.length = 0;
      const cancelOld = byId("run-reply-send");
      press("run-reply-send");
      await waitForState(() => byId("run-reply-check"), "uncertain receipt");
      if (!text("run-reply-error").includes("Check before resending") || text("run-reply-error").includes("not sent")) issues.push("false refusal on " + delivery);
      if (!byId("run-reply-send").disabled || !byId("run-reply-do").disabled) issues.push("unverified dispatch unlocked");
      cancelOld.click();
      press("run-reply-check");
      await waitForState(() => byId("run-reply-send") && !byId("run-reply-send").disabled && !byId("run-reply-check"), "recheck the run");
      if (sent.length !== 1 || byId("run-reply-text").value !== "-x keep the old key names") issues.push("recheck resent or lost the draft");
    }
    delivery = "";
    window.setTimeout = realTimer;

    // 10. Send a plain reply on the desktop or "do it" (after Yes) on the phone.
    sent.length = 0;
    if (phone) {
      press("run-reply-do");
      await waitForState(() => byId("run-reply-confirm"), "asked again");
      press("run-reply-confirm");
    } else {
      press("run-reply-send");
    }
    await waitForState(() => byId("run-reply-sent") && !byId("run-reply-panel"), "reply sent");
    const wantReply = { text: "-x keep the old key names", execute: phone, dot_id: "eva" };
    if (phone) wantReply.expected_reply_revision = "b".repeat(64);
    if (sent.length !== 1 || sent[0].url !== "/api/runs/" + WAITING + "/reply" || JSON.stringify(sent[0].body) !== JSON.stringify(wantReply)) {
      issues.push("reply body: " + JSON.stringify(sent));
    }
    if (!text("run-reply-sent").includes(phone ? "asked to make the changes" : "current instructions")) issues.push("sent notice: " + text("run-reply-sent"));
    if (document.activeElement?.tagName !== "H1") issues.push("focus after sending must be on the heading");
    await waitForState(() => (document.querySelector(".detail-chips")?.textContent || "").includes("Running"), "the run is working again");
    if (byId("run-reply-panel")) issues.push("no reply box while the run works");
    noOverflow("after the reply");

    // 11. An older Eva (no run_start, no run_reply) gets no form and no reply box; a run on
    //     another machine gets no reply box either. What a waiting run asks is shown all the same.
    const view = await import("/ui/view-runs.js");
    const apart = document.createElement("div");
    view.renderRunsList(apart, { data: { runs: [] }, onFilter() {} });
    if (apart.querySelector("#new-run-open, #new-run-panel")) issues.push("no New run without run_start");
    const waitingRun = { id: "run-20261203-150000-c3d4", title: "Plan it", state: "waiting", plan: { text: "Which key should stay?" } };
    view.renderRunDetail(apart, { run: waitingRun });
    if (apart.querySelector("#run-reply-panel, #run-reply-jump")) issues.push("no reply box without run_reply");
    if (!(apart.querySelector("#run-plan-panel")?.textContent || "").includes("Which key should stay?")) issues.push("the plan must show without run_reply too");
    const blank = { text: "", busy: false, confirming: false, error: "", errorField: "" };
    view.renderRunDetail(apart, { run: { ...waitingRun, machine: "gpu-box" }, reply: blank });
    if (apart.querySelector("#run-reply-panel")) issues.push("a run on another machine has no reply box");
    view.renderRunDetail(apart, { run: { ...waitingRun, reply_available: false }, reply: blank });
    if (apart.querySelector("#run-reply-panel, #run-plan-panel, #run-reply-jump") || !apart.textContent.includes("on the host")) issues.push("unavailable checkpoint");
    view.renderRunDetail(apart, { run: waitingRun, reply: blank });
    if (!apart.querySelector("#run-reply-text")) issues.push("a waiting run on this computer has the reply box");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/settings",
        "/new-run.js",
        driver,
        "new-run-result",
        &[("1280,800", false), ("390,844", true)],
        20000,
    );
}



#[test]
fn run_approval_card_offers_folder_and_agent_with_labels_and_plain_words() {
    let view = web_text("ui/view-chat.js");
    let app = web_text("ui/app.js");
    let api = web_text("ui/api.js");
    let css = web_text("css/chat.css");

    // Only a waiting start_workbench_run card with the daemon's `run` values gets the choices.
    assert!(view.contains(r#"payload.tool !== "start_workbench_run""#) && view.contains("const run = payload.run;"));
    // Two selects, each with a visible label tied to it; ids carry the card (it can show twice).
    for (id, label) in [("approval-run-folder-", "Folder"), ("approval-run-agent-", "Agent")] {
        assert!(view.contains(&format!(r#""{id}" + suffix"#)), "{id} must carry the card id");
        assert!(view.contains(&format!(r#"el("label", {{ class: "field-label", attrs: {{ for: {} }}, text: "{label}" }})"#, if label == "Folder" { "folderId" } else { "agentId" })), "label {label}");
    }
    assert!(view.contains(r#"const suffix = card.id + (inline ? "-inline" : "");"#));
    // The folders and agents come from the run route; none is written into the page.
    assert!(view.contains("runFolderChoices(route)") && view.contains("runAgentChoices(route)"));
    for id in ["omp-gemini", "claude-cli", "/home/user/work", "eva-scratch"] {
        assert!(!view.contains(id), "ui/view-chat.js must not name {id}");
    }
    // Plain words, and the run route rule said out loud.
    for words in ["(the folder Eva chose)", "Approving starts the run in ", "Runs are set to Antigravity only, so this run uses Antigravity.", "(not found on the server)"] {
        assert!(view.contains(words), "ui/view-chat.js must say {words:?}");
    }
    assert!(view.contains(r#"disabled: disabled || onlyAgy"#), "under agy-only the agent cannot be changed");
    // Only what changed is sent, and only with an approval; other clients send nothing new.
    assert!(view.contains("if (folder && folder !== run.repo) out.repo = folder;") && view.contains("if (agent && agent !== run.profile) out.profile = agent;"));
    assert!(view.contains(r#"onConfirmDecide(card.id, "approve", "", runOverrides())"#));
    assert!(app.contains(r#"decision === "approve" ? overrides : null"#));
    assert!(api.contains("if (overrides && typeof overrides === \"object\" && Object.keys(overrides).length) body.overrides = overrides;"));
    assert!(app.contains("fetchWorkbenchRoute()") && app.contains("function ensureRunCardRoute()"));
    // Phone width: the two fields share a row only when there is room, and long paths wrap.
    assert!(css.contains(".approval-run-choices") && css.contains("minmax(min(100%, 220px), 1fr)"));
    assert!(css.contains(".approval-run-path") && css.contains("overflow-wrap: anywhere"));
    // The New run form names project folders as such.
    assert!(web_text("ui/view-runs.js").contains(r#"label = name + " (project)""#));
}

#[test]
fn preview_checks_a_runs_changed_folder_and_agent_like_eva() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();
    let decide = |id: &str, body: Value| http_post(addr, &format!("/api/approvals/{id}/decide"), &body.to_string());
    // A chat turn asks for a run and waits for the decision on its card.
    let turn = std::thread::spawn(move || {
        http_post(addr, "/api/dots/eva/chat/stream", &serde_json::json!({ "message": "Start a workbench run that needs approval" }).to_string())
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let card = loop {
        let card = json_of(&http_get(addr, "/api/approvals/apr-run-wait-01").2)["approval"].clone();
        if card["status"] == "pending" {
            break card;
        }
        assert!(std::time::Instant::now() < deadline, "the run card did not appear");
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    let payload: Value = serde_json::from_str(card["action_payload_json"].as_str().unwrap()).unwrap();
    assert_eq!(payload["run"]["repo"], "/home/user/demo-repo");

    for (overrides, status, code) in [
        (serde_json::json!({ "repo": "/home/user/secret" }), "403 Forbidden", "folder_not_allowed"),
        (serde_json::json!({ "repo": "/home/user/work/../secret" }), "403 Forbidden", "folder_not_allowed"),
        (serde_json::json!({ "profile": "no-such-agent" }), "422 Unprocessable Entity", "unknown_agent"),
        (serde_json::json!({ "profile": "codex-cli" }), "422 Unprocessable Entity", "agent_not_installed"),
        (serde_json::json!({ "task": "Something else" }), "400 Bad Request", "bad_overrides"),
    ] {
        let sentence = assert_refusal(decide("apr-run-wait-01", serde_json::json!({ "decision": "approve", "overrides": overrides })), status, code, None);
        assert!(sentence.ends_with("Nothing was decided.") || code == "bad_overrides", "{sentence}");
    }
    assert_eq!(json_of(&http_get(addr, "/api/approvals/apr-run-wait-01").2)["approval"]["status"], "pending");
    // Another kind of card takes no overrides.
    assert_refusal(
        decide("apr-20261203-01", serde_json::json!({ "decision": "approve", "overrides": { "repo": "/home/user/work" } })),
        "422 Unprocessable Entity",
        "overrides_not_allowed",
        None,
    );

    let (status, _, body) = decide("apr-run-wait-01", serde_json::json!({ "decision": "approve", "overrides": { "repo": "/home/user/web-app", "profile": "claude-cli" } }));
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    let card = json_of(&body)["card"].clone();
    assert_eq!(card["title"], "Start a Workbench run in web-app");
    assert!(card["body"].as_str().unwrap().contains("Agent: Claude subscription"), "{card}");
    assert!(card["body"].as_str().unwrap().ends_with("You changed the folder and the agent before approving."), "{card}");
    assert!(turn.join().unwrap().0.starts_with("HTTP/1.1 200"));
    assert_eq!(json_of(&http_get(addr, "/api/approvals/apr-20261203-01").2)["approval"]["status"], "pending");
    handle.stop();
}

#[test]
fn run_approval_card_folder_and_agent_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping run approval card browser test: no headless browser installed");
        return;
    };

    let driver = r##"
    const byId = (id) => document.getElementById(id);
    const sent = [];
    const origFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
      const url = typeof input === "string" ? input : input.url;
      if (init && init.method === "POST" && url.endsWith("/decide")) sent.push({ url, body: JSON.parse(init.body) });
      return origFetch(input, init);
    };
    function choose(node, value) {
      node.focus();
      node.value = value;
      node.dispatchEvent(new Event("change", { bubbles: true }));
    }
    function labelled(node) {
      const label = node && document.querySelector('label[for="' + node.id + '"]');
      if (!label || !label.textContent.trim()) issues.push("no visible label for " + (node ? node.id : "a select"));
      return label ? label.textContent.trim() : "";
    }
    function noOverflow(step) {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(step + ": page wider than the window: " + document.documentElement.scrollWidth + " > " + window.innerWidth);
      }
      for (const s of document.querySelectorAll(".approval-run-choices select")) {
        if (s.getBoundingClientRect().right > window.innerWidth + 1) issues.push(step + ": a select runs past the window");
      }
    }
    let runId = "";
    const live = () => document.querySelector(`.approval-card.is-inline[data-approval-id="${runId}"]`);
    async function askForRun() {
      const input = await waitForState(
        () => document.querySelector(".chat-thread-item") && byId("chat-input"),
        "chat composer ready",
      );
      input.value = "Start a workbench run that needs approval";
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await waitForState(() => byId("chat-send-btn")?.disabled === false, "account ready to request a run");
      if (byId("chat-input")?.value !== input.value) issues.push("run prompt lost before sending");
      byId("chat-send-btn").click();
      const card = await waitForState(
        () => {
          const card = document.querySelector('.approval-card.is-inline[data-approval-id^="apr-run-wait-01"][data-approval-status="pending"]');
          return card && card.querySelector("select.approval-run-folder") ? card : null;
        },
        "run card with its choices",
      );
      if (card) {
        // A second run has its own approval, independent of the first decision.
        const id = card.dataset.approvalId;
        if (runId ? id === runId || !/^apr-run-wait-01-\d+$/.test(id) : id !== "apr-run-wait-01") {
          issues.push("unexpected run approval id: " + id);
        }
        runId = id;
      }
      return card;
    }

    // 1. The card offers the folder and the agent, chosen as the run would use them.
    let card = await askForRun();
    if (card) {
      const folder = card.querySelector("select.approval-run-folder");
      const agent = card.querySelector("select.approval-run-agent");
      if (labelled(folder) !== "Folder" || labelled(agent) !== "Agent") issues.push("labels must be Folder and Agent");
      if (folder.value !== "/home/user/demo-repo") issues.push("folder preselected: " + folder.value);
      if (agent.value !== "omp-gemini") issues.push("agent preselected: " + agent.value);
      const folderValues = Array.from(folder.options).map((o) => o.value);
      for (const want of ["/home/user/demo-repo", "/home/user/work", "/home/user/web-app"]) {
        if (!folderValues.includes(want)) issues.push("folder missing: " + want + " in " + folderValues.join(","));
      }
      if (!Array.from(folder.options).some((o) => o.textContent === "web-app (project)")) issues.push("a project folder is named as one");
      if (Array.from(agent.options).some((o) => o.value === "codex-cli")) issues.push("an agent that is not installed is not offered");
      if (agent.disabled) issues.push("the agent can be changed under the default route");
      noOverflow("run card");

      // 2. Change both: the line above the buttons follows, and approving sends only those two fields.
      choose(folder, "/home/user/web-app");
      choose(agent, "claude-cli");
      const where = card.querySelector(".approval-run-where").textContent;
      if (!where.includes("/home/user/web-app") || !where.includes("Claude subscription")) issues.push("where line: " + where);
      const approve = Array.from(card.querySelectorAll("button")).find((b) => b.textContent.trim() === "Allow once");
      approve?.click();
      await waitForState(() => sent.length && !live(), "approved, and the card is gone");
      const want = { decision: "approve", overrides: { repo: "/home/user/web-app", profile: "claude-cli" } };
      if (sent.length !== 1 || !sent[0].url.endsWith("/api/approvals/" + runId + "/decide") || JSON.stringify(sent[0].body) !== JSON.stringify(want)) issues.push("decide request: " + JSON.stringify(sent));
    }

    // 3. Approving without touching anything sends what every client always sent.
    sent.length = 0;
    card = await askForRun();
    if (card) {
      Array.from(card.querySelectorAll("button")).find((b) => b.textContent.trim() === "Allow once")?.click();
      await waitForState(() => sent.length && !live(), "approved unchanged, and the card is gone");
      if (sent.length !== 1 || !sent[0].url.endsWith("/api/approvals/" + runId + "/decide") || JSON.stringify(sent[0].body) !== JSON.stringify({ decision: "approve" })) issues.push("unchanged decide request: " + JSON.stringify(sent));
    }
    noOverflow("after deciding");

    // 4. A scratch folder that does not exist yet is asked for by name (the server makes it); a
    //    route without folders (an older Eva) gives no choices; agy-only offers Antigravity only.
    const chat = await import("/ui/view-chat.js");
    const run = { repo: "/home/user/demo-repo", profile: "omp-gemini", workflow: "explain-loop", policy: "default" };
    const route = {
      policy: "default",
      run_profile: "omp-gemini",
      profiles: [
        { id: "omp-gemini", label: "Gemini on Vertex", installed: true, allowed: true },
        { id: "claude-cli", label: "Claude subscription", installed: true, allowed: true },
        { id: "agy-cli", label: "Antigravity (Gemini subscription)", installed: true, allowed: true },
      ],
      run_folders: [
        { kind: "default", path: "/home/user/demo-repo", name: "demo-repo", exists: true, inside: true },
        { kind: "scratch", path: "/home/user/eva-scratch", name: "eva-scratch", exists: false, inside: true },
      ],
    };
    const fresh = chat.runCardChoices(run, route);
    const scratchOption = fresh.folders.find((f) => f.path === "/home/user/eva-scratch");
    if (!scratchOption || scratchOption.value !== "scratch") issues.push("a missing scratch folder must be asked for by name: " + JSON.stringify(fresh.folders));
    if (JSON.stringify(chat.runCardOverrides(run, "scratch", "omp-gemini")) !== JSON.stringify({ repo: "scratch" })) issues.push("scratch override");
    if (chat.runCardOverrides(run, run.repo, run.profile) !== null) issues.push("nothing changed must send no overrides");
    const agy = chat.runCardChoices({ ...run, profile: "agy-cli", policy: "agy-only" }, route);
    if (!agy.onlyAgy || agy.agents.map((a) => a.value).join() !== "agy-cli") issues.push("agy-only agents: " + JSON.stringify(agy.agents));
    const odd = chat.runCardChoices({ ...run, repo: "/home/user/demo-repo/services/api" }, route);
    if (odd.folders[0].value !== "/home/user/demo-repo/services/api" || !odd.folders[0].label.includes("(the folder Eva chose)")) issues.push("a folder inside an allowed one stays first: " + JSON.stringify(odd.folders));
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/",
        "/run-approval-card.js",
        driver,
        "run-approval-card-result",
        &[("1280,800", false), ("390,844", true)],
        20000,
    );
}



#[test]
fn terminal_and_new_ui_assets_are_embedded_safe_and_valid_js() {
    // 1. Terminal JS & CSS embedded and linked in index.html
    let term_js_asset = eva_web::asset("ui/view-terminal.js").expect("ui/view-terminal.js must be embedded");
    let term_css_asset = eva_web::asset("css/terminal.css").expect("css/terminal.css must be embedded");
    assert_eq!(term_js_asset.content_type, "application/javascript; charset=utf-8");
    assert_eq!(term_css_asset.content_type, "text/css; charset=utf-8");

    let html = std::str::from_utf8(eva_web::asset("index.html").expect("index.html").bytes)
        .expect("utf-8 index.html");
    assert!(html.contains(r#"href="/css/terminal.css""#), "index.html must link terminal.css");
    // The menu has no entry for it. Search and the first page of Settings lead to it.
    for path in ["ui/app.js", "ui/settings-links.js"] {
        let src = std::str::from_utf8(eva_web::asset(path).expect(path).bytes).expect("utf-8");
        assert!(src.contains("#/terminal"), "{path} must lead to the terminal");
    }
    assert!(!html.contains("<style"), "index.html must not contain inline <style> tags");

    // 2. Strict CSP & safety scan across ALL embedded JS modules
    assert!(eva_web::CSP.contains("default-src 'none'"));
    assert!(eva_web::CSP.contains("script-src 'self'"));
    assert!(eva_web::CSP.contains("style-src 'self'"));
    assert!(!eva_web::CSP.contains("unsafe-inline"));
    assert!(!eva_web::CSP.contains("unsafe-eval"));

    let term_js = std::str::from_utf8(term_js_asset.bytes).expect("utf-8 view-terminal.js");
    assert!(
        !term_js.contains(".style.") && !term_js.contains("setAttribute(\"style\""),
        "ui/view-terminal.js must stay 100% style-src 'self' compliant with zero inline style mutations"
    );

    for path in eva_web::asset_paths() {
        if !path.starts_with("ui/") || !path.ends_with(".js") {
            continue;
        }
        let src = std::str::from_utf8(eva_web::asset(path).unwrap().bytes).expect("utf-8 js");
        for forbidden in [
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
            "eval(",
            "new Function(",
        ] {
            assert!(
                !src.contains(forbidden),
                "{path} must not use forbidden API {forbidden}"
            );
        }
    }

    // 3. Syntax-check every ui/*.js file with `node --check` when Node.js is available
    let has_node = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if has_node {
        let web_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("web");
        for path in eva_web::asset_paths() {
            if !path.starts_with("ui/") || !path.ends_with(".js") {
                continue;
            }
            let file_path = web_dir.join(path);
            let out = Command::new("node")
                .arg("--check")
                .arg(&file_path)
                .output()
                .unwrap_or_else(|e| panic!("node --check {}: {e}", file_path.display()));
            assert!(
                out.status.success(),
                "node --check failed for {path}:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}

#[test]
fn preview_serves_harness_questions_plugin_crud_and_terminal_routes() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // Health advertises new features
    let (status, _, body) = http_get(addr, "/api/health");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let health: Value = serde_json::from_str(&body).expect("valid health JSON");
    let features = health["features"].as_array().expect("features array");
    for feat in ["freehand", "questions", "terminal", "mcp_server", "plugin_crud"] {
        assert!(
            features.iter().any(|f| f == feat),
            "health features missing `{feat}`: {features:?}"
        );
    }

    // Harness settings GET / PUT / 422 / install-batteries
    let (status, _, body) = http_get(addr, "/api/settings/harness");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let hs: Value = serde_json::from_str(&body).expect("valid harness settings JSON");
    assert_eq!(hs["chat_engine"], "harness");
    assert_eq!(hs["freehand"]["has_acp"], true);
    assert!(!hs["local_lanes"].as_array().unwrap().is_empty());
    let avail = hs["available_agents"]
        .as_array()
        .expect("available_agents array");
    for expected_id in ["harness", "freehand", "omp", "claude", "codex", "agy", "pi"] {
        assert!(
            avail.iter().any(|a| a["id"] == expected_id),
            "available_agents missing `{expected_id}`: {avail:?}"
        );
    }
    let pi_agent = avail.iter().find(|a| a["id"] == "pi").expect("pi entry");
    assert_eq!(pi_agent["supports_chat"], false);
    let wb_opts = hs["wb_options"].as_object().expect("wb_options object");
    let wf_list = wb_opts["workflows"].as_array().expect("wb_options.workflows");
    assert!(wf_list.iter().any(|w| w["id"] == "explain-loop" && w["recommended"] == true));
    assert!(wf_list.iter().any(|w| w["id"] == "sdlc"));
    assert!(wf_list.iter().any(|w| w["id"] == "direct"));
    let prof_list = wb_opts["profiles"].as_array().expect("wb_options.profiles");
    assert!(prof_list.iter().any(|p| p["id"] == "freehand" && p["available"] == true));

    // FreeHand: active connection, ChatGPT plan, and the switch at the Gemini limit.
    assert_eq!(hs["freehand"]["active_connection"], "vertex");
    assert_eq!(hs["freehand"]["active_connection_name"], "Vertex AI");
    assert_eq!(hs["freehand"]["active_is_chatgpt"], false);
    assert_eq!(hs["freehand"]["switch_on_limit"], false);
    assert_eq!(hs["freehand"]["chatgpt_signed_in"], false);
    let fh_conns = hs["freehand"]["connections"].as_array().expect("freehand.connections");
    assert!(fh_conns.iter().any(|c| c["id"] == "chatgpt" && c["chatgpt_plan"] == true));
    assert!(fh_conns.iter().any(|c| c["id"] == "vertex" && c["chatgpt_plan"] == false));
    let (status, _, body) = http_put(addr, "/api/settings/harness", r#"{"freehand":{"switch_on_limit":true}}"#);
    assert_eq!(status, "HTTP/1.1 200 OK");
    let limit_on: Value = serde_json::from_str(&body).expect("switch_on_limit JSON");
    assert_eq!(limit_on["freehand"]["switch_on_limit"], true);
    assert_eq!(limit_on["freehand"]["provider"], hs["freehand"]["provider"]);
    assert_eq!(limit_on["freehand"]["active_connection_name"], "Vertex AI");

    let (status, _, body) = http_put(
        addr,
        "/api/settings/harness",
        r#"{"chat_engine":"freehand","chat_mode":"plan","freehand":{"provider":"openai-chat","effort":"high","enable_thinking":true}}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let updated: Value = serde_json::from_str(&body).expect("updated harness JSON");
    assert_eq!(updated["chat_engine"], "freehand");
    assert_eq!(updated["chat_mode"], "plan");
    assert_eq!(updated["freehand"]["provider"], "openai-chat");
    assert_eq!(updated["freehand"]["effort"], "high");

    for cli_engine in ["omp", "claude", "codex", "agy"] {
        let (status, _, body) = http_put(
            addr,
            "/api/settings/harness",
            &format!(r#"{{"chat_engine":"{cli_engine}"}}"#),
        );
        assert_eq!(status, "HTTP/1.1 200 OK", "engine {cli_engine} must be accepted");
        let switched: Value = serde_json::from_str(&body).expect("switched harness JSON");
        assert_eq!(switched["chat_engine"], cli_engine);
    }

    let (status, _, _) = http_put(addr, "/api/settings/harness", r#"{"chat_engine":"bogus"}"#);
    assert_eq!(status, "HTTP/1.1 422 Unprocessable Entity");

    let (status, _, body) = http_post(addr, "/api/local/freehand/install-batteries", "{}");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let bat: Value = serde_json::from_str(&body).expect("batteries JSON");
    assert_eq!(bat["ok"], true);
    assert_eq!(bat["mcp_configured"], true);
    assert_eq!(bat["hooks_configured"], true);
    assert!(!bat["installed_files"].as_array().unwrap().is_empty());

    // Multi-question batches GET / POST answer / SSE plan stream
    let (status, _, body) = http_get(addr, "/api/questions");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let qs: Value = serde_json::from_str(&body).expect("questions JSON");
    let batches = qs["batches"].as_array().expect("batches array");
    assert_eq!(batches.len(), 1);
    let batch_id = batches[0]["id"].as_str().expect("batch id").to_string();

    let (status, _, body) = http_post(
        addr,
        &format!("/api/questions/{batch_id}/answer"),
        r#"{"cancelled":false,"answers":[{"question_id":"target","selected":["staging"],"custom_text":null}]}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let answered: Value = serde_json::from_str(&body).expect("answered JSON");
    assert_eq!(answered["ok"], true);
    assert_eq!(answered["batch_id"], batch_id);

    let (status, _, _) = http_post(
        addr,
        &format!("/api/questions/{batch_id}/answer"),
        r#"{"cancelled":true,"answers":[]}"#,
    );
    assert_eq!(status, "HTTP/1.1 404 Not Found");

    let (status, _, sse_body) = http_post(
        addr,
        "/api/dots/eva/chat/stream",
        r#"{"message":"Draft a plan","thread_id":"th-main","chat_mode":"plan","chat_engine":"freehand"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(sse_body.contains("event: todo"), "plan stream should emit todo event");
    assert!(sse_body.contains("event: questions"), "plan stream should emit questions event");

    // Enriched plugins list + 16-hex account ID tools + full account CRUD
    let (status, _, body) = http_get(addr, "/api/local/plugins?fresh=1");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let plugins_json: Value = serde_json::from_str(&body).expect("plugins JSON");
    let plugins = plugins_json["plugins"].as_array().expect("plugins array");
    let gh = plugins.iter().find(|p| p["id"] == "github").expect("github plugin");
    assert_eq!(gh["account_id"], "a1b2c3d4e5f60001");
    assert!(!gh["accounts"].as_array().unwrap().is_empty());
    assert!(plugins.iter().all(|p| p["preview"] == true
        && p["fields"] == serde_json::json!([])
        && p["setup_steps"] == serde_json::json!([])));

    let (status, _, body) = http_get(addr, "/api/local/plugins/a1b2c3d4e5f60001/tools");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let gh_tools: Value = serde_json::from_str(&body).expect("github hex tools JSON");
    assert_eq!(gh_tools["groups"][0]["label"], "Reads");

    let (status, _, body) = http_post(
        addr,
        "/api/local/plugins/accounts",
        r#"{"service":"gmail","label":"Work Mail","fields":{"email":"user@example.com"},"secrets":{"app_password":"demo-secret-value"},"read_only":true,"enabled_harnesses":["eva","freehand"]}"#,
    );
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    assert!(!body.contains("demo-secret-value") && !body.contains("user@example.com"));
    let (status, _, body) = http_post(
        addr,
        "/api/local/plugins/accounts",
        r#"{"service":"gmail","label":"Work Mail","read_only":true,"enabled_harnesses":["eva","freehand"]}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let created: Value = serde_json::from_str(&body).expect("created account JSON");
    assert_eq!(created["ok"], true);
    let new_acc_id = created["account"]["id"].as_str().expect("new account id").to_string();
    assert_eq!(new_acc_id.len(), 16, "account id should be 16 hex chars");
    assert_eq!(created["account"]["fields"], serde_json::json!({}));
    for (field, value) in [
        ("fields", serde_json::json!({"host":"demo-private-value"})),
        ("secrets", serde_json::json!({"token":"demo-private-value"})),
        ("api_key", serde_json::json!("demo-private-value")),
        ("enabled_harnesses", serde_json::json!(["demo-private-value"])),
    ] {
        let mut input = serde_json::json!({"read_only":false});
        input[field] = value;
        let (status, _, body) = http_put(
            addr,
            &format!("/api/local/plugins/accounts/{new_acc_id}"),
            &input.to_string(),
        );
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
        assert!(!body.contains("demo-private-value"));
        input["label"] = serde_json::json!("Second");
        input["service"] = serde_json::json!("github");
        let (status, _, body) = http_post(addr, "/api/local/plugins/accounts", &input.to_string());
        assert_eq!(status, "HTTP/1.1 400 Bad Request");
        assert!(!body.contains("demo-private-value"));
    }
    let (_, _, check) = http_get(addr, "/api/local/plugins");
    let refreshed: Value = serde_json::from_str(&check).unwrap();
    assert!(!check.contains("demo-private-value"));
    let gmail = refreshed["plugins"].as_array().unwrap().iter().find(|p| p["id"] == "gmail").unwrap();
    assert_eq!(gmail["accounts"].as_array().unwrap().len(), 1);
    assert_eq!(gmail["accounts"][0]["read_only"], true);

    let (status, _, body) = http_post(
        addr,
        &format!("/api/local/plugins/accounts/{new_acc_id}/test"),
        "{}",
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let tested: Value = serde_json::from_str(&body).expect("tested account JSON");
    assert_eq!(tested["ready"], true);
    assert_eq!(tested["tools_count"], 0);

    let (status, _, body) = http_put(
        addr,
        &format!("/api/local/plugins/accounts/{new_acc_id}"),
        r#"{"read_only":false,"enabled_harnesses":["eva","freehand","omp"]}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let edited: Value = serde_json::from_str(&body).expect("edited account JSON");
    assert_eq!(edited["account"]["read_only"], false);

    let (status, _, body) = http_request(
        addr,
        "DELETE",
        &format!("/api/local/plugins/accounts/{new_acc_id}"),
        None,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let deleted: Value = serde_json::from_str(&body).expect("deleted account JSON");
    assert_eq!(deleted["ok"], true);

    // Web Terminal presets + sessions lifecycle
    let (status, _, body) = http_get(addr, "/api/local/terminal/presets");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let presets: Value = serde_json::from_str(&body).expect("presets JSON");
    assert_eq!(presets["enabled"], true);
    assert!(presets["presets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == "freehand-login-chatgpt"));

    let (status, _, body) = http_post(
        addr,
        "/api/local/terminal/sessions",
        r#"{"preset":"freehand-login-chatgpt","cols":96,"rows":30}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let created_term: Value = serde_json::from_str(&body).expect("created terminal JSON");
    let term_id = created_term["session_id"].as_str().expect("session_id").to_string();
    assert!(!created_term["ws_ticket"].as_str().unwrap().is_empty());
    assert_eq!(created_term["cols"], 96);
    assert_eq!(created_term["rows"], 30);

    let (status, _, body) = http_request(
        addr,
        "DELETE",
        &format!("/api/local/terminal/sessions/{term_id}"),
        None,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let closed_term: Value = serde_json::from_str(&body).expect("closed terminal JSON");
    assert_eq!(closed_term["ok"], true);

    handle.stop();
}

#[test]
fn js_unit_checks_for_router_plugins_questions_and_terminal_ansi() {
    let has_node = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_node {
        return;
    }

    let web_ui_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/ui");
    let script = format!(
        r##"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const base = {base:?};
const load = (name) => import(pathToFileURL(base + "/" + name).href);

const router = await load("router.js");
const parsed = router.parseHash("#/terminal?preset=freehand-login-chatgpt&cwd=/home/user/demo-repo");
assert.equal(parsed.name, "terminal");
assert.equal(parsed.params.preset, "freehand-login-chatgpt");
assert.equal(parsed.params.cwd, "/home/user/demo-repo");

const plugins = await load("view-plugins.js");
assert.equal(
  plugins.pluginAccountId({{ id: "github", account_id: "a1b2c3d4e5f60001", accounts: [{{ id: "ffff000011112222", ready: true }}] }}),
  "a1b2c3d4e5f60001"
);
assert.equal(
  plugins.pluginAccountId({{ id: "github", accounts: [{{ id: "1111222233334444", ready: false }}, {{ id: "5555666677778888", ready: true }}] }}),
  "5555666677778888"
);
assert.equal(plugins.pluginAccountId({{ id: "github" }}), "github");

const components = await load("components.js");
const batch = {{
  id: "qb-1",
  title: "Setup choices",
  questions: [
    {{
      id: "q1",
      header: "Mode",
      prompt: "Pick a mode",
      multi_select: false,
      options: [
        {{ id: "fast", label: "Fast", recommended: false }},
        {{ id: "safe", label: "Safe", recommended: true }}
      ]
    }},
    {{
      id: "q2",
      header: "Checks",
      prompt: "Pick checks",
      multi_select: true,
      options: [
        {{ id: "unit", label: "Unit tests", recommended: true }},
        {{ id: "scan", label: "Secret scan", recommended: true }}
      ]
    }}
  ]
}};
const draft = components.initQuestionDraft(batch);
assert.deepEqual(draft.q1.selected, ["safe"]);
assert.deepEqual(draft.q2.selected, ["unit", "scan"]);
const formatted = components.formatQuestionBatchAnswers(batch, {{
  cancelled: false,
  answers: [
    {{ question_id: "q1", selected: ["safe"], custom_text: null }},
    {{ question_id: "q2", selected: ["unit"], custom_text: "plus clippy" }}
  ]
}});
assert.ok(formatted.includes("Safe"));
assert.ok(formatted.includes("plus clippy"));

const term = await load("view-terminal.js");
const buf = new term.AnsiScreenBuffer(80, 24);
buf.write("\x1b[1;32mReady\x1b[0m\r\nOpen https://example.com/auth/callback?code=123\r\n");
const text = buf.plainText();
assert.ok(text.includes("Ready"));
assert.ok(text.includes("https://example.com/auth/callback?code=123"));
assert.equal(buf.detectedUrls.length, 1);
assert.equal(buf.detectedUrls[0], "https://example.com/auth/callback?code=123");
assert.equal(term.keyEventToTerminalSequence({{ key: "Enter" }}), "\r");
assert.equal(term.keyEventToTerminalSequence({{ key: "Backspace" }}), "\x7f");
assert.equal(term.keyEventToTerminalSequence({{ key: "ArrowUp" }}), "\x1b[A");
assert.equal(term.keyEventToTerminalSequence({{ key: "c", ctrlKey: true }}), "\x03");
console.log("JS_UNIT_OK");
"##,
        base = web_ui_dir.to_string_lossy()
    );

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&script)
        .output()
        .expect("run node unit checks");
    assert!(
        out.status.success(),
        "node JS unit checks failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("JS_UNIT_OK"),
        "expected JS_UNIT_OK output"
    );
}

#[test]
fn chat_composer_control_strip_agents_and_quick_run_contract() {
    let chat_js = std::str::from_utf8(eva_web::asset("ui/view-chat.js").unwrap().bytes)
        .expect("utf-8 view-chat.js");
    let app_js = std::str::from_utf8(eva_web::asset("ui/app.js").unwrap().bytes)
        .expect("utf-8 app.js");
    let settings_js = std::str::from_utf8(eva_web::asset("ui/view-settings.js").unwrap().bytes)
        .expect("utf-8 view-settings.js");
    let chat_css = std::str::from_utf8(eva_web::asset("css/chat.css").unwrap().bytes)
        .expect("utf-8 chat.css");

    // 1. One message box with one row of controls inside .chat-composer-wrap
    let wrap_pos = chat_js
        .find(r#"{ class: "chat-composer-wrap" }"#)
        .expect("view-chat.js must render .chat-composer-wrap");
    let wrap_tail = &chat_js[wrap_pos..wrap_pos + 160];
    assert!(
        wrap_tail.contains("noModelBar") && wrap_tail.contains("form") && !wrap_tail.contains("controlsBar") && !wrap_tail.contains("quickRunPanel"),
        "lean composer must mount only noModelBar + form inside .chat-composer-wrap:\n{wrap_tail}"
    );
    for id in [
        "chat-composer-footer",
        "chat-plus",
        "chat-composer-project",
        "chat-composer-mode",
        "chat-open-work",
        "chat-send-btn",
        "chat-stop-btn",
    ] {
        assert!(chat_js.contains(id), "view-chat.js missing #{id}");
    }
    for old in ["chat-options", "chat-composer-engine", "chat-model-connection", "chat-plugins-pill", "Think deeply"] {
        assert!(!chat_js.contains(old), "the old options panel came back: {old}");
    }

    // 2. app.js eagerly loads harness settings on Chat route entry, handles all chat engines, and wires stopChat
    let chat_route_pos = app_js
        .find(r#"} else if (state.route.name === "chat") {"#)
        .expect("chat route branch in app.js");
    let chat_route_slice = &app_js[chat_route_pos..chat_route_pos + 260];
    assert!(
        chat_route_slice.contains("loadHarnessSettings({ silent: true })"),
        "Chat route must eagerly call loadHarnessSettings({{ silent: true }}):\n{chat_route_slice}"
    );
    assert!(app_js.contains("stopChat("), "app.js must call stopChat() on stop");
    for eng in ["harness", "freehand", "omp", "claude", "codex", "agy", "classic"] {
        assert!(app_js.contains(&format!("\"{eng}\"")), "app.js missing chat engine {eng}");
    }

    // 3. Settings displays all connected daemon agents from available_agents
    assert!(settings_js.contains("id: \"settings-connected-agents\""));

    // 4. Chat and Work share the style of the message box, without gradients
    let box_css = std::str::from_utf8(eva_web::asset("css/message-box.css").unwrap().bytes).expect("utf-8 message-box.css");
    assert!(box_css.contains(".box-row") && box_css.contains(".box-send"));
    assert!(!chat_css.contains("gradient(") && !box_css.contains("gradient("), "the message box must not use gradients");
    let work_js = std::str::from_utf8(eva_web::asset("ui/work-box.js").unwrap().bytes).expect("utf-8 work-box.js");
    assert!(chat_js.contains("boxRow(") && work_js.contains("boxRow("), "Chat and Work must draw the same row");

    // 5. Node.js ESM unit tests for dynamic agent filtering, fallback, quick run choices, and settings choices
    let has_node = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_node {
        return;
    }

    let web_ui_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/ui");
    let script = format!(
        r##"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const base = {base:?};
const load = (name) => import(pathToFileURL(base + "/" + name).href);

const chat = await load("view-chat.js");
const settings = await load("view-settings.js");

// Fallback while loading always offers Eva Native + FreeHand
const fallbackAgents = chat.chatCapableAgents(null, "");
assert.deepEqual(fallbackAgents.map((a) => a.id), ["harness", "freehand"]);

// Dynamic population from available_agents includes all chat-capable available agents and excludes pi/unavailable
const sampleHarness = {{
  chat_engine: "harness",
  chat_mode: "chat",
  available_agents: [
    {{ id: "harness", label: "Eva Native", kind: "native", available: true, ready: true, detail: "Built-in", supports_chat: true, supports_runs: false, supports_plan: true, login_preset: null, wb_profile: null }},
    {{ id: "freehand", label: "FreeHand", kind: "cli", available: true, ready: false, detail: "CLI", supports_chat: true, supports_runs: true, supports_plan: true, login_preset: "freehand-login-chatgpt", wb_profile: "freehand" }},
    {{ id: "omp", label: "Oh-My-Pi (OMP)", kind: "cli", available: true, ready: true, detail: "CLI", supports_chat: true, supports_runs: true, supports_plan: true, login_preset: null, wb_profile: "omp-claude" }},
    {{ id: "claude", label: "Claude Code", kind: "cli", available: true, ready: true, detail: "CLI", supports_chat: true, supports_runs: true, supports_plan: true, login_preset: null, wb_profile: "claude-cli" }},
    {{ id: "codex", label: "Codex CLI", kind: "cli", available: false, ready: false, detail: "Missing", supports_chat: true, supports_runs: true, supports_plan: true, login_preset: null, wb_profile: "codex-cli" }},
    {{ id: "agy", label: "Antigravity", kind: "cli", available: true, ready: true, detail: "CLI", supports_chat: true, supports_runs: true, supports_plan: true, login_preset: null, wb_profile: "agy-cli" }},
    {{ id: "pi", label: "Pi CLI", kind: "cli", available: true, ready: true, detail: "Runs only", supports_chat: false, supports_runs: true, supports_plan: true, login_preset: null, wb_profile: "pi" }}
  ],
  wb_options: {{
    workflows: [
      {{ id: "explain-loop", label: "Plan & review first", description: "Plans first", recommended: true }},
      {{ id: "sdlc", label: "Full build & verify", description: "Full build", recommended: false }},
      {{ id: "direct", label: "Fast direct run", description: "Direct", recommended: false }}
    ],
    profiles: [
      {{ id: "freehand", label: "FreeHand", available: true }},
      {{ id: "omp-claude", label: "Oh-My-Pi (OMP)", available: true }},
      {{ id: "codex-cli", label: "Codex CLI", available: false }}
    ]
  }}
}};

const dynAgents = chat.chatCapableAgents(sampleHarness, "omp");
assert.deepEqual(dynAgents.map((a) => a.id), ["harness", "freehand", "omp", "claude", "agy"]);
assert.equal(dynAgents.find((a) => a.id === "freehand").login_preset, "freehand-login-chatgpt");
assert.equal(dynAgents.find((a) => a.id === "omp").ready, true);

// Quick run workflow, profile, and active-project folder choices
const workflows = chat.quickRunWorkflowChoices(sampleHarness);
assert.deepEqual(workflows.map((w) => w.id), ["explain-loop", "sdlc", "direct"]);
assert.equal(workflows[0].recommended, true);

const sampleRoute = {{
  policy: "default",
  run_profile: "omp-claude",
  profiles: [
    {{ id: "omp-claude", label: "Oh-My-Pi (OMP)", installed: true, allowed: true }},
    {{ id: "agy-cli", label: "Antigravity", installed: true, allowed: true }}
  ],
  run_folders: [
    {{ kind: "default", path: "/home/user/demo-repo", name: "demo-repo", exists: true }},
    {{ kind: "project", path: "/home/user/web-app", name: "web-app", exists: true }}
  ]
}};
const profChoices = chat.quickRunProfileChoices(sampleHarness, sampleRoute);
assert.equal(profChoices.onlyAgy, false);
assert.equal(profChoices.profiles[0].id, "auto");
assert.ok(profChoices.profiles.some((p) => p.id === "freehand"));
assert.ok(profChoices.profiles.some((p) => p.id === "omp-claude"));
assert.ok(!profChoices.profiles.some((p) => p.id === "codex-cli"));

const agyLocked = chat.quickRunProfileChoices(sampleHarness, {{ ...sampleRoute, policy: "agy-only" }});
assert.equal(agyLocked.onlyAgy, true);
assert.deepEqual(agyLocked.profiles.map((p) => p.id), ["auto", "agy-cli"]);

const folderChoices = chat.quickRunFolderChoices(
  sampleRoute,
  [{{ id: "p_web", name: "web-app", folder: "/home/user/web-app" }}],
  "p_web"
);
assert.equal(folderChoices.defaultValue, "/home/user/web-app");

// New chats can start with every installed program that answers in Chat, and with Classic
const {{ programsOf }} = await load("chat-programs.js");
assert.deepEqual(programsOf(sampleHarness).map((c) => c.id), ["freehand", "omp", "claude", "agy", "classic"]);
assert.ok(programsOf(sampleHarness)[0].detail.startsWith("Needs setup"));

// Execute renderChat & renderSettings against a lightweight DOM shim to verify real DOM tree & events
class MiniNode {{
  constructor(tag) {{
    this.tagName = tag;
    this.children = [];
    this.attrs = new Map();
    this.listeners = new Map();
    this.dataset = {{}};
    this.style = {{}};
    this.className = "";
    this.textContent = "";
    this.id = "";
    this.value = "";
    this.checked = false;
    this.disabled = false;
    this.hidden = false;
    this.scrollHeight = 40;
  }}
  append(...nodes) {{
    for (const n of nodes) {{
      if (!n) continue;
      if (n.tagName === "#fragment") {{
        for (const c of n.children) this.children.push(c);
      }} else {{
        this.children.push(n);
      }}
    }}
  }}
  replaceChildren(...nodes) {{
    this.children = [];
    this.append(...nodes);
  }}
  removeAttribute(k) {{ this.attrs.delete(k); }}
  setAttribute(k, v) {{
    const s = String(v);
    this.attrs.set(k, s);
    if (k === "id") this.id = s;
    if (k === "class") this.className = s;
  }}
  getAttribute(k) {{
    if (k === "id" && this.id) return this.id;
    if (k === "class" && this.className) return this.className;
    return this.attrs.has(k) ? this.attrs.get(k) : null;
  }}
  addEventListener(ev, fn) {{
    if (!this.listeners.has(ev)) this.listeners.set(ev, []);
    this.listeners.get(ev).push(fn);
  }}
  click() {{
    for (const fn of this.listeners.get("click") || []) fn({{ target: this, currentTarget: this, preventDefault() {{}} }});
  }}
  get childElementCount() {{ return this.children.filter((c) => c instanceof MiniNode && c.tagName !== "#text").length; }}
  findAll(pred, out = []) {{
    if (pred(this)) out.push(this);
    for (const c of this.children) {{
      if (c instanceof MiniNode) c.findAll(pred, out);
    }}
    return out;
  }}
  find(pred) {{ return this.findAll(pred)[0] || null; }}
  cloneNode() {{
    const copy = new MiniNode(this.tagName);
    copy.className = this.className;
    for (const c of this.children) copy.children.push(c instanceof MiniNode ? c.cloneNode(true) : c);
    return copy;
  }}
  querySelector(sel) {{
    const want = String(sel || "").trim().toUpperCase();
    return this.find((n) => n.tagName === want);
  }}
}}
const iconSvg = new MiniNode("SVG");
iconSvg.className = "icon";
iconSvg.append(new MiniNode("USE"));
const iconTpl = {{ content: {{ firstElementChild: iconSvg }} }};
globalThis.addEventListener = () => {{}};
globalThis.Node = MiniNode;
globalThis.location = {{ hash: "" }};
globalThis.document = {{
  activeElement: null,
  createElement: (tag) => new MiniNode(String(tag).toUpperCase()),
  createElementNS: (_ns, tag) => new MiniNode(String(tag).toUpperCase()),
  createDocumentFragment: () => new MiniNode("#fragment"),
  createTextNode: (t) => {{ const n = new MiniNode("#text"); n.textContent = String(t); return n; }},
  getElementById: (id) => (id === "icon-tpl" ? iconTpl : null),
  querySelector: (sel) => (sel === "svg" ? iconSvg : null),
}};

const root = new MiniNode("DIV");

// First paint (harnessSettings === null): the row stands inside the message box, and Eva Native gets the message
chat.renderChat(root, {{
  loading: false,
  dots: [{{ id: "eva", name: "Eva", role: "Assistant", enabled: true }}],
  activeDotId: "eva",
  threads: [],
  messages: [],
  approvals: [],
  chatMode: "chat",
  chatEngine: "",
  harnessSettings: null,
  onPickChatModel: () => {{}},
  onSelectDot: () => {{}},
  onSelectThread: () => {{}},
  onNewThread: () => {{}},
  onDraftChange: () => {{}},
  onSend: () => {{}},
  onStop: () => {{}},
  onRetry: () => {{}},
}});
const firstWrap = root.find((n) => n.className.split(" ").includes("chat-composer-wrap"));
assert.ok(firstWrap, "first paint must render .chat-composer-wrap");
assert.equal(firstWrap.find((n) => n.id === "chat-controls-bar"), null, "lean composer must not mount #chat-controls-bar");
const row = (at) => at.find((n) => n.id === "chat-composer-footer").children.map((n) => n.id).filter(Boolean);
assert.deepEqual(row(firstWrap), ["chat-plus", "chat-composer-project", "chat-model-picker", "chat-send-btn"]);
assert.equal(firstWrap.find((n) => n.id === "chat-model-picker").dataset.agent, "harness");

// Loaded state with connected agents + active project
chat.renderChat(root, {{
  loading: false,
  dots: [{{ id: "eva", name: "Eva", role: "Assistant", enabled: true }}],
  activeDotId: "eva",
  threads: [{{ id: "th-1", title: "Work", project_id: "p_web" }}],
  activeThreadId: "th-1",
  projects: [{{ id: "p_web", name: "web-app", folder: "/home/user/web-app" }}],
  messages: [],
  approvals: [],
  runRoute: sampleRoute,
  chatMode: "chat",
  chatEngine: "freehand",
  harnessSettings: sampleHarness,
  onPickChatModel: () => {{}},
  onChangeChatMode: () => {{}},
  onPickThreadProject: () => {{}},
  onSelectDot: () => {{}},
  onSelectThread: () => {{}},
  onNewThread: () => {{}},
  onDraftChange: () => {{}},
  onSend: () => {{}},
  onStop: () => {{}},
  onRetry: () => {{}},
}});
const wrap = root.find((n) => n.className.split(" ").includes("chat-composer-wrap"));
assert.deepEqual(row(wrap), ["chat-plus", "chat-composer-project", "chat-composer-mode", "chat-model-picker", "chat-send-btn"]);
assert.equal(wrap.find((n) => n.id === "chat-model-picker").dataset.agent, "freehand");
assert.equal(wrap.find((n) => n.id === "chat-composer-project").dataset.value, "p_web");
const signinLink = wrap.find((n) => n.id === "chat-agent-signin-link");
assert.ok(signinLink && String(signinLink.getAttribute("href") || "").includes("#/terminal?preset=freehand-login-chatgpt"), "freehand needs sign-in link");

// Settings renders all available_agents including run-only Pi CLI
const settingsRoot = new MiniNode("DIV");
settings.renderSettings(settingsRoot, {{
  harnessSettings: {{ data: sampleHarness }},
}});
const connectedBlock = settingsRoot.find((n) => n.id === "settings-connected-agents");
assert.ok(connectedBlock, "#settings-connected-agents must render in Settings");
const listedAgents = connectedBlock.findAll((n) => n.getAttribute("data-available-agent")).map((n) => n.getAttribute("data-available-agent"));
assert.deepEqual(listedAgents, ["harness", "freehand", "omp", "claude", "codex", "agy", "pi"]);
console.log("CHAT_FLOW_UNIT_OK");
"##,
        base = web_ui_dir.to_string_lossy()
    );

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&script)
        .output()
        .expect("run node chat flow unit checks");
    assert!(
        out.status.success(),
        "node chat flow unit checks failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("CHAT_FLOW_UNIT_OK"),
        "expected CHAT_FLOW_UNIT_OK output"
    );
}

#[test]
fn chat_composer_strip_and_quick_run_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping chat_composer_strip_and_quick_run_in_headless_browser: no headless browser installed");
        return;
    };

    let driver = r##"
    const byId = (id) => document.getElementById(id);
    const noOverflow = (step) => {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(step + ": horizontal overflow " + document.documentElement.scrollWidth + " > " + window.innerWidth);
      }
    };

    // 1. The row of the message box, with the agents behind the model button.
    await waitForState(() => Boolean(document.querySelector("#chat-model-picker:enabled")), "the model button");

    const wrap = document.querySelector(".chat-composer-wrap");
    const footer = byId("chat-composer-footer");
    if (!wrap || !footer || !wrap.contains(footer)) {
      issues.push("#chat-composer-footer must render inside .chat-composer-wrap");
    }
    if (byId("chat-controls-bar") || byId("chat-mode-pills") || byId("chat-quick-run-panel")) {
      issues.push("lean chat must not render old multi-layer controls bar or quick-run panel");
    }

    if ((await boxKit.models()).length < 2) await waitForState(() => document.querySelectorAll("#chat-model-picker-menu .model-row").length > 1, "models in the menu");
    const accounts = Array.from(document.querySelectorAll("#chat-model-picker-menu .model-row")).map((row) => row.dataset.account || "");
    for (const id of ["host:codex", "host:claude", "omp:openai", "local"]) {
      if (!accounts.includes(id)) issues.push("missing models of " + id + " (got " + accounts.join(",") + ")");
    }
    if (accounts.some((id) => id.includes(":pi"))) issues.push("run-only pi agent must not show in the menu of Chat");
    noOverflow("the menu of models");
    byId("chat-model-picker").click();
    await waitForState(() => !byId("chat-model-picker-menu"), "the menu closes");
    if (boxKit.value("chat-composer-project") === undefined) issues.push("missing #chat-composer-project in the row");
    await boxKit.open("chat-plus");
    if (!(byId("chat-open-work")?.getAttribute("href") || "").startsWith("#/work")) issues.push("missing the way to a Work session");
    noOverflow("the plus list");
    await boxKit.close("chat-plus");
    noOverflow("chat initial");

    // 2. Switch to OMP and FreeHand (showing the sign-in link for FreeHand)
    await boxKit.use("omp");
    await boxKit.use("freehand");
    await waitForState(
      () => Boolean(byId("chat-agent-signin-link")),
      "freehand sign-in terminal link shown"
    );
    const signinHref = byId("chat-agent-signin-link")?.getAttribute("href") || "";
    if (!signinHref.includes("#/terminal?preset=freehand-login-chatgpt")) {
      issues.push("unexpected sign-in link href: " + signinHref);
    }
    noOverflow("chat after agent switch");

    // 3. Settings displays all connected daemon agents including Pi CLI
    window.location.hash = "#/settings";
    await waitForState(() => Boolean(byId("settings-connected-agents")), "settings connected agents rendered");
    const settingsAgents = Array.from(document.querySelectorAll('#settings-connected-agents [data-available-agent]'))
      .map((el) => el.getAttribute("data-available-agent"));
    for (const id of ["harness", "freehand", "omp", "claude", "codex", "agy", "pi"]) {
      if (!settingsAgents.includes(id)) issues.push("settings missing available agent: " + id);
    }
    noOverflow("settings harness panel");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/",
        "/chat-composer-flow.js",
        driver,
        "chat-composer-flow-result",
        &[("1280,800", false), ("375,667", true)],
        20000,
    );
}

#[test]
fn preview_serves_artifact_freeform_vertex_and_terminal_preset() {
    let server = PreviewServer::bind("127.0.0.1:0").expect("bind loopback preview");
    let handle = server.spawn();
    let addr = handle.addr();

    // 1. Safe PNG artifact endpoint returns valid 1x1 PNG with nosniff + no-store
    let mut stream = TcpStream::connect(addr).expect("connect to preview");
    stream
        .write_all(
            b"GET /api/files/artifact?path=%2Fhome%2Fuser%2Fdemo-repo%2Frender.png HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        )
        .expect("write artifact request");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("read artifact response");
    let sep = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("HTTP separator");
    let head = std::str::from_utf8(&raw[..sep]).expect("utf-8 headers");
    let body = &raw[sep + 4..];
    assert!(head.starts_with("HTTP/1.1 200 OK"), "unexpected status:\n{head}");
    assert!(head.contains("Content-Type: image/png"), "missing image/png:\n{head}");
    assert!(head.contains("X-Content-Type-Options: nosniff"), "missing nosniff:\n{head}");
    assert!(head.contains("Cache-Control: no-store"), "missing no-store:\n{head}");
    assert!(body.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]), "expected PNG signature");

    // 2. Disallowed traversal & secret artifact paths rejected with 400
    for bad in [
        "/api/files/artifact?path=",
        "/api/files/artifact?path=..%2Fsecret.png",
        "/api/files/artifact?path=%2Fhome%2Fuser%2F.freehand%2Fauth.json",
    ] {
        let (status, _, _) = http_get(addr, bad);
        assert_eq!(status, "HTTP/1.1 400 Bad Request", "expected 400 for {bad}");
    }

    // 3. Freeform chat_mode + vertex FreeHand provider accepted and reflected
    let (status, _, body) = http_put(
        addr,
        "/api/settings/harness",
        r#"{"chat_mode":"freeform","freehand":{"provider":"vertex"}}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let updated: Value = serde_json::from_str(&body).expect("valid harness JSON");
    assert_eq!(updated["chat_mode"], "freeform");
    assert_eq!(updated["freehand"]["provider"], "vertex");
    assert_eq!(updated["freehand"]["vertex_configured"], true);
    assert_eq!(updated["freehand"]["logged_in"], true);
    let fh_agent = updated["available_agents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["id"] == "freehand")
        .expect("freehand agent");
    assert_eq!(fh_agent["ready"], true);

    // 4. Terminal presets include freehand-login-vertex
    let (status, _, body) = http_get(addr, "/api/local/terminal/presets");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let presets: Value = serde_json::from_str(&body).expect("presets JSON");
    assert!(
        presets["presets"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["id"] == "freehand-login-vertex" && p["command_preview"] == "freehand login vertex --default"),
        "missing freehand-login-vertex preset: {presets}"
    );

    // 5. Canned chat reply for 3D scene includes safe relative artifact markdown image & file link
    let (status, _, sse_body) = http_post(
        addr,
        "/api/dots/eva/chat/stream",
        r#"{"message":"Render a 3D scene","thread_id":"th-main","chat_mode":"freeform"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    assert!(
        sse_body.contains("/api/files/artifact?path=%2Fhome%2Fuser%2Fdemo-repo%2Frender.png"),
        "expected inline artifact image in SSE stream"
    );

    handle.stop();
}

#[test]
fn phase4_inline_artifacts_lightbox_freeform_vertex_and_onboarding() {
    let has_node = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_node {
        return;
    }

    let handle = spawn_preview_ready(PreviewScenario::Default);
    let base_url = format!("http://{}", handle.addr());
    let web_ui_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/ui");

    let script = format!(
        r##"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const base = {base:?};
const serverBase = {server_base:?};
const load = (name) => import(pathToFileURL(base + "/" + name).href);

// Lightweight DOM + FileReader + relative fetch shim targeting live PreviewServer
class MiniNode {{
  constructor(tag) {{
    this.tagName = tag;
    this.children = [];
    this.parentNode = null;
    this.attrs = new Map();
    this.listeners = new Map();
    this.dataset = {{}};
    this.style = {{}};
    this.className = "";
    this.textContent = "";
    this.id = "";
    this.value = "";
    this.src = "";
    this.open = false;
    this.checked = false;
    this.disabled = false;
    this.hidden = false;
    this.scrollHeight = 40;
  }}
  append(...nodes) {{
    for (const n of nodes) {{
      if (!n) continue;
      if (n.tagName === "#fragment") {{
        for (const c of n.children) {{
          c.parentNode = this;
          this.children.push(c);
        }}
      }} else {{
        n.parentNode = this;
        this.children.push(n);
      }}
    }}
  }}
  remove() {{
    if (!this.parentNode) return;
    this.parentNode.children = this.parentNode.children.filter((c) => c !== this);
    this.parentNode = null;
  }}
  replaceChildren(...nodes) {{
    this.children = [];
    this.append(...nodes);
  }}
  setAttribute(k, v) {{
    const s = String(v);
    this.attrs.set(k, s);
    if (k === "id") this.id = s;
    if (k === "class") this.className = s;
    if (k === "open") this.open = true;
  }}
  removeAttribute(k) {{
    this.attrs.delete(k);
    if (k === "open") this.open = false;
  }}
  getAttribute(k) {{
    if (k === "id" && this.id) return this.id;
    if (k === "class" && this.className) return this.className;
    return this.attrs.has(k) ? this.attrs.get(k) : null;
  }}
  addEventListener(ev, fn) {{
    if (!this.listeners.has(ev)) this.listeners.set(ev, []);
    this.listeners.get(ev).push(fn);
  }}
  showModal() {{ this.open = true; this.attrs.set("open", ""); }}
  close() {{ this.open = false; this.attrs.delete("open"); }}
  matches(sel) {{
    const s = String(sel || "").trim();
    if (s.startsWith(".")) return this.className.split(/\s+/).includes(s.slice(1));
    if (s.startsWith("#")) return this.id === s.slice(1);
    if (s === "img[data-artifact-src]") return this.tagName === "IMG" && this.attrs.has("data-artifact-src");
    if (s === "[data-artifact-download]") return this.attrs.has("data-artifact-download");
    if (s === "img.chat-artifact-img") return this.tagName === "IMG" && this.className.split(/\s+/).includes("chat-artifact-img");
    return this.tagName === s.toUpperCase();
  }}
  closest(sel) {{
    let cur = this;
    while (cur) {{
      if (cur.matches(sel)) return cur;
      cur = cur.parentNode;
    }}
    return null;
  }}
  findAll(pred, out = []) {{
    if (pred(this)) out.push(this);
    for (const c of this.children) {{
      if (c instanceof MiniNode) c.findAll(pred, out);
    }}
    return out;
  }}
  find(pred) {{ return this.findAll(pred)[0] || null; }}
  querySelectorAll(sel) {{ return this.findAll((n) => n.matches(sel)); }}
  querySelector(sel) {{ return this.querySelectorAll(sel)[0] || null; }}
  cloneNode() {{
    const copy = new MiniNode(this.tagName);
    copy.className = this.className;
    for (const c of this.children) copy.append(c instanceof MiniNode ? c.cloneNode(true) : c);
    return copy;
  }}
  click() {{
    let cur = this;
    const ev = {{ target: this, currentTarget: this, preventDefault() {{}} }};
    while (cur) {{
      ev.currentTarget = cur;
      for (const fn of cur.listeners.get("click") || []) fn(ev);
      cur = cur.parentNode;
    }}
  }}
  get childElementCount() {{ return this.children.filter((c) => c instanceof MiniNode && c.tagName !== "#text").length; }}
}}

const bodyNode = new MiniNode("BODY");
const iconSvg = new MiniNode("SVG");
iconSvg.className = "icon";
iconSvg.append(new MiniNode("USE"));
const iconTpl = {{ content: {{ firstElementChild: iconSvg }} }};
globalThis.addEventListener = () => {{}};
globalThis.Node = MiniNode;
globalThis.document = {{
  body: bodyNode,
  activeElement: null,
  createElement: (tag) => new MiniNode(String(tag).toUpperCase()),
  createElementNS: (_ns, tag) => new MiniNode(String(tag).toUpperCase()),
  createDocumentFragment: () => new MiniNode("#fragment"),
  createTextNode: (t) => {{ const n = new MiniNode("#text"); n.textContent = String(t); return n; }},
  getElementById: (id) => (id === "icon-tpl" ? iconTpl : bodyNode.find((n) => n.id === id)),
  querySelector: (sel) => (sel === "svg" ? iconSvg : null),
}};
globalThis.FileReader = class {{
  readAsDataURL(blob) {{
    blob.arrayBuffer().then((buf) => {{
      const mime = blob.type || "application/octet-stream";
      this.result = "data:" + mime + ";base64," + Buffer.from(buf).toString("base64");
      if (this.onload) this.onload();
    }}).catch((err) => {{ if (this.onerror) this.onerror(err); }});
  }}
}};

const realFetch = globalThis.fetch;
let sawAuthHeader = false;
globalThis.fetch = (input, init = {{}}) => {{
  const url = typeof input === "string" && input.startsWith("/") ? serverBase + input : input;
  if (init && init.headers && init.headers.Authorization === "Bearer demo-token") {{
    sawAuthHeader = true;
  }}
  return realFetch(url, init);
}};

const api = await load("api.js");
const md = await load("markdown.js");
const chat = await load("view-chat.js");
const settings = await load("view-settings.js");
const firstSteps = await load("view-first-steps.js");

// 1. Markdown safe artifact parsing: allows ONLY /api/files/artifact?...
const frag = md.renderMarkdown([
  "Rendered output:",
  "",
  "![Scene preview](/api/files/artifact?path=%2Fhome%2Fuser%2Fdemo-repo%2Frender.png)",
  "",
  "Untrusted: ![ext](https://example.com/a.png) ![js](javascript:alert(1)) ![data](data:image/png;base64,AAAA)",
  "",
  "File: [scene.blend](/api/files/artifact?path=%2Fhome%2Fuser%2Fdemo-repo%2Fscene.blend)",
].join("\n"));
const box = new MiniNode("DIV");
box.append(frag);
bodyNode.append(box);

const imgs = box.querySelectorAll("img[data-artifact-src]");
assert.equal(imgs.length, 1, "only safe /api/files/artifact image may emit <img>");
assert.equal(box.findAll((n) => n.tagName === "IMG").length, 1, "untrusted image syntaxes must never emit <img>");
const fig = box.find((n) => n.className.includes("chat-artifact-figure"));
assert.ok(fig, "must render <figure class='chat-artifact-figure'>");
assert.equal(fig.getAttribute("data-artifact-state"), "loading");
const dlBtns = box.querySelectorAll("[data-artifact-download]");
assert.equal(dlBtns.length, 2, "expected figure download button + non-image file link");
const fileLink = box.find((n) => n.className.includes("chat-artifact-file-link"));
assert.ok(fileLink && fileLink.getAttribute("data-artifact-download").includes("scene.blend"));

// 2. Authenticated hydration via FileReader data: URL (strict CSP img-src 'self' data:)
const memStorage = new Map();
globalThis.sessionStorage = {{
  getItem: (k) => memStorage.get(k) || null,
  setItem: (k, v) => memStorage.set(k, String(v)),
  removeItem: (k) => memStorage.delete(k),
}};
api.setToken("demo-token");
chat.hydrateArtifactImages(box);
// The picture goes through fetch, a blob and a FileReader. A busy computer needs its time for that.
for (const end = Date.now() + 30000; fig.getAttribute("data-artifact-state") === "loading" && Date.now() < end;) {{
  await new Promise((r) => setTimeout(r, 5));
}}
assert.equal(sawAuthHeader, true, "artifact fetch must include Authorization Bearer header");
assert.ok(imgs[0].src.startsWith("data:image/png;base64,"), "hydrated img.src must be data:image/png;base64,... got " + imgs[0].src);
assert.equal(fig.getAttribute("data-artifact-state"), "ready");

// 3. Clicking zoom button opens native <dialog class="dialog chat-lightbox">
box.addEventListener("click", chat.handleArtifactClick);
const zoomBtn = box.find((n) => n.className.includes("chat-artifact-img-btn"));
zoomBtn.click();
const lightbox = bodyNode.find((n) => n.id === "chat-lightbox");
assert.ok(lightbox && lightbox.open === true, "clicking artifact image must open #chat-lightbox dialog");
const lbImg = lightbox.find((n) => n.id === "chat-lightbox-img");
assert.ok(lbImg && lbImg.src.startsWith("data:image/png;base64,"));
lightbox.find((n) => n.id === "chat-lightbox-close").click();
assert.equal(lightbox.open, false);

// 4. Lean empty Chat: no readiness wall or 4-card starter stack; clean footer with Open in Work link
const chatRoot = new MiniNode("DIV");
bodyNode.append(chatRoot);
const sampleHarness = {{
  chat_engine: "freehand",
  chat_mode: "freeform",
  available_agents: [
    {{ id: "harness", label: "Eva Native", kind: "native", available: true, ready: true, detail: "Built-in", supports_chat: true, supports_runs: false, supports_plan: true }},
    {{ id: "freehand", label: "FreeHand", kind: "cli", available: true, ready: true, detail: "Google Vertex AI (gcloud ADC)", supports_chat: true, supports_runs: true, supports_plan: true, login_preset: "freehand-login-vertex" }}
  ],
  freehand: {{ available: true, has_acp: true, logged_in: true, vertex_configured: true, provider: "vertex", version: "0.1.3" }},
  local_lanes: []
}};
chat.renderChat(chatRoot, {{
  loading: false,
  dots: [{{ id: "eva", name: "Eva", role: "Assistant", enabled: true }}],
  activeDotId: "eva",
  threads: [],
  messages: [],
  approvals: [],
  lanesData: {{ lanes: [{{ id: "l1", enabled: true, reachable: true }}] }},
  pluginsData: {{ plugins: [{{ id: "blender-server", status: "connected", accounts: [{{ id: "1" }}] }}] }},
  chatMode: "freeform",
  chatEngine: "freehand",
  harnessSettings: sampleHarness,
  onSelectDot: () => {{}},
  onSelectThread: () => {{}},
  onNewThread: () => {{}},
  onDraftChange: () => {{}},
  onSend: () => {{}},
  onStop: () => {{}},
  onRetry: () => {{}},
}});
assert.equal(chatRoot.find((n) => n.id === "chat-readiness-strip"), null, "lean empty chat must not render readiness strip");
assert.equal(chatRoot.find((n) => n.id === "chat-starter-cards"), null, "lean empty chat must not render 4-card starter wall");
assert.ok(chatRoot.find((n) => n.id === "chat-composer-footer"), "lean chat must render #chat-composer-footer");
assert.ok(chatRoot.find((n) => n.id === "chat-plus"), "lean chat must render the button of the plus list");

// 5. Settings Vertex provider + Freeform default mode + Vertex terminal sign-in link
const settingsRoot = new MiniNode("DIV");
settings.renderSettings(settingsRoot, {{ harnessSettings: {{ data: sampleHarness }} }});
const providerSelect = settingsRoot.find((n) => n.id === "settings-freehand-provider");
const providerVals = providerSelect.findAll((n) => n.tagName === "OPTION").map((o) => o.value);
assert.ok(providerVals.includes("default") && providerVals.includes("vertex"), "Settings must include default and vertex FreeHand providers");
const modeSelect = settingsRoot.find((n) => n.id === "settings-chat-mode");
assert.ok(modeSelect.findAll((n) => n.tagName === "OPTION").some((o) => o.value === "freeform"), "Settings must include freeform default mode");
const vertexLink = settingsRoot.find((n) => n.id === "settings-freehand-login-vertex");
assert.ok(vertexLink && vertexLink.getAttribute("href") === "#/terminal?preset=freehand-login-vertex");
assert.ok(settingsRoot.find((n) => n.id === "settings-freehand-status").find((n) => n.textContent.includes("Vertex AI ready")));

// 6. First Steps upgraded readiness strip + 4 starter cards + Vertex terminal button
const fsRoot = new MiniNode("DIV");
firstSteps.renderFirstSteps(fsRoot, {{
  hardware: {{ hardware: {{ os: "linux", arch: "x86_64", ram_gib: 32 }} }},
  doctor: {{ rows: [] }},
  lanes: {{ lanes: [{{ id: "l1", enabled: true, reachable: true }}] }},
  packs: {{ packs: [] }},
  plugins: {{ plugins: [{{ id: "blender-server", status: "connected" }}] }},
  harnessSettings: sampleHarness,
}});
assert.ok(fsRoot.find((n) => n.id === "first-steps-readiness-strip"));
assert.equal(fsRoot.findAll((n) => n.getAttribute("data-starter-id")).length, 4);
assert.equal(fsRoot.find((n) => n.id === "first-steps-open-terminal-vertex").getAttribute("href"), "#/terminal?preset=freehand-login-vertex");
assert.equal(fsRoot.querySelector("#first-step-model-accounts"), null, "older hosts omit account setup");

// Account setup is optional. It neither replaces Eva Native setup nor marks a model ready.
firstSteps.renderFirstSteps(fsRoot, {{
  modelConnectionsAvailable: true,
  lanes: {{ lanes: [] }},
}});
assert.equal(fsRoot.querySelector("#first-step-model-accounts").getAttribute("href"), "#/models");
assert.match(fsRoot.querySelector("#first-steps-openrouter").querySelector("summary").textContent, /Eva Native/);
assert.ok(fsRoot.querySelector("#first-steps-ask-btn").disabled);

console.log("PHASE4_UNIT_OK");
"##,
        base = web_ui_dir.to_string_lossy(),
        server_base = base_url,
    );

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&script)
        .output()
        .expect("run node phase4 checks");
    handle.stop();

    assert!(
        out.status.success(),
        "phase4 node checks failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("PHASE4_UNIT_OK"),
        "expected PHASE4_UNIT_OK output"
    );
}

#[test]
fn phase4_artifacts_lightbox_freeform_vertex_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping phase4_artifacts_lightbox_freeform_vertex_in_headless_browser: no headless browser installed");
        return;
    };

    let driver = r##"
    const byId = (id) => document.getElementById(id);
    const noOverflow = (step) => {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(step + ": horizontal overflow " + document.documentElement.scrollWidth + " > " + window.innerWidth);
      }
    };

    // 1. Lean composer footer mounted
    await waitForState(() => Boolean(byId("chat-composer-footer") && byId("chat-input")), "lean composer mounted");
    noOverflow("lean composer ready");

    // 2. Send a 3D render prompt -> verify CSP-safe data:image/png hydration & naturalWidth > 0 + lightbox
    const input = byId("chat-input");
    input.value = "Render a 3D scene";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    // The draft can be edited before the host account has been checked.
    // Send only when the reviewed destination becomes available.
    await waitForState(() => byId("chat-send-btn")?.disabled === false, "render account ready");
    if (byId("chat-input")?.value !== "Render a 3D scene") issues.push("render prompt lost during account check");
    byId("chat-send-btn")?.click();

    await waitForState(
      () => {
        const fig = document.querySelector('.chat-artifact-figure[data-artifact-state="ready"]');
        const img = fig?.querySelector("img.chat-artifact-img");
        return Boolean(img && img.src.startsWith("data:image/png;base64,") && img.complete && img.naturalWidth > 0);
      },
      "inline artifact image hydrated with naturalWidth > 0"
    );
    noOverflow("artifact image rendered");

    document.querySelector(".chat-artifact-img-btn")?.click();
    await waitForState(() => Boolean(byId("chat-lightbox")?.open && byId("chat-lightbox-img")?.naturalWidth > 0), "lightbox opened");
    noOverflow("lightbox open");
    byId("chat-lightbox-close")?.click();
    await waitForState(() => !byId("chat-lightbox")?.open, "lightbox closed");

    // 3. Settings has Vertex AI provider + Freeform default mode + Vertex terminal link
    window.location.hash = "#/settings";
    await waitForState(() => Boolean(byId("settings-freehand-provider")), "settings harness loaded");
    if (!document.querySelector('#settings-freehand-provider option[value="vertex"]')) {
      issues.push("missing vertex option in #settings-freehand-provider");
    }
    if (!document.querySelector('#settings-chat-mode option[value="freeform"]')) {
      issues.push("missing freeform option in #settings-chat-mode");
    }
    if (byId("settings-freehand-login-vertex")?.getAttribute("href") !== "#/terminal?preset=freehand-login-vertex") {
      issues.push("missing vertex terminal sign-in link in settings");
    }
    noOverflow("settings phase 4");

    // 4. First Steps has live readiness strip + 4 starter cards
    window.location.hash = "#/first-steps";
    await waitForState(() => Boolean(byId("first-steps-readiness-strip") && byId("first-steps-starter-cards")), "first steps phase 4 loaded");
    if (document.querySelectorAll("#first-steps-starter-cards [data-starter-id]").length !== 4) {
      issues.push("first steps expected 4 starter cards");
    }
    noOverflow("first steps phase 4");
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/",
        "/phase4-flow.js",
        driver,
        "phase4-flow-result",
        &[("1280,800", false), ("390,844", true)],
        20000,
    );
}



#[test]
fn preview_serves_session_allow_approval_and_endpoints() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    // /api/health advertises session_tool_allows.
    let (h_status, _, h_body) = http_get(addr, "/api/health");
    assert_eq!(h_status, "HTTP/1.1 200 OK");
    let health: Value = serde_json::from_str(&h_body).expect("parse health JSON");
    assert!(
        health["features"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == "session_tool_allows")),
        "health features must include session_tool_allows: {health}"
    );

    // Negative case: a general cargo command never emits session_allow_key and ignores allow_session.
    let cmd_turn = thread::spawn(move || {
        http_post(
            addr,
            "/api/dots/eva/chat/stream",
            &serde_json::json!({
                "message": "Run check that needs approval and wait",
                "thread_id": "th-main"
            })
            .to_string(),
        )
    });
    let cmd_deadline = Instant::now() + Duration::from_secs(10);
    let cmd_card = loop {
        let (st, _, body) = http_get(addr, "/api/approvals/apr-harness-wait-01");
        if st == "HTTP/1.1 200 OK" {
            let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            if parsed["approval"]["status"] == "pending" {
                break parsed["approval"].clone();
            }
        }
        assert!(Instant::now() < cmd_deadline, "general command approval card did not appear");
        thread::sleep(Duration::from_millis(40));
    };
    let cmd_payload: Value = serde_json::from_str(
        cmd_card["action_payload_json"]
            .as_str()
            .expect("action_payload_json string"),
    )
    .expect("parse command payload JSON");
    assert!(cmd_payload.get("session_allow_key").is_none());
    let (cd_status, _, cd_body) = http_post(
        addr,
        "/api/approvals/apr-harness-wait-01/decide",
        &serde_json::json!({ "decision": "approve", "allow_session": true }).to_string(),
    );
    assert_eq!(cd_status, "HTTP/1.1 200 OK", "{cd_body}");
    let cmd_decided: Value = serde_json::from_str(&cd_body).expect("parse cmd decide response");
    assert!(cmd_decided.get("session_allowed").is_none());
    assert!(cmd_turn.join().unwrap().0.starts_with("HTTP/1.1 200"));
    let (_, _, empty_after_cmd) = http_get(addr, "/api/dots/eva/session-allows?thread_id=th-main");
    let empty_listed: Value = serde_json::from_str(&empty_after_cmd).expect("parse session allows");
    assert_eq!(empty_listed["allows"].as_array().unwrap().len(), 0);

    // Positive case: a scoped safe app action offers session_allow_key = "scoped" with public label only.
    let turn = thread::spawn(move || {
        http_post(
            addr,
            "/api/dots/eva/chat/stream",
            &serde_json::json!({
                "message": "Open Calculator and wait for approval",
                "thread_id": "th-main"
            })
            .to_string(),
        )
    });

    let deadline = Instant::now() + Duration::from_secs(10);
    let card = loop {
        let (st, _, body) = http_get(addr, "/api/approvals/apr-harness-scoped-01");
        if st == "HTTP/1.1 200 OK" {
            let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            if parsed["approval"]["status"] == "pending" {
                break parsed["approval"].clone();
            }
        }
        assert!(Instant::now() < deadline, "scoped approval card did not appear");
        thread::sleep(Duration::from_millis(40));
    };

    let payload: Value = serde_json::from_str(
        card["action_payload_json"]
            .as_str()
            .expect("action_payload_json string"),
    )
    .expect("parse payload JSON");
    assert_eq!(payload["session_allow_key"], "scoped");
    assert_eq!(payload["session_allow_label"], "opening Calculator");
    assert!(
        !card["action_payload_json"]
            .as_str()
            .unwrap()
            .contains("scoped:v1:"),
        "card payload must never expose a persisted grant ID"
    );

    // Today links to the conversation that owns this request, without copying the command or grant key.
    let (_, _, body) = http_get(addr, "/api/today");
    let today: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(today["approval_threads"], serde_json::json!([
        {"dot_id": "eva", "thread_id": "th-main", "count": 1}
    ]));
    assert!(!body.contains("scoped:v1:") && !body.contains("open -a Calculator"));
    let (_, _, body) = http_get(addr, "/api/dots/eva/activity?thread_id=th-main");
    let activity: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(activity["activity"]["approval_id"], card["id"]);

    // Decide with allow_session: true.
    let (d_status, _, d_body) = http_post(
        addr,
        "/api/approvals/apr-harness-scoped-01/decide",
        &serde_json::json!({ "decision": "approve", "allow_session": true }).to_string(),
    );
    assert_eq!(d_status, "HTTP/1.1 200 OK", "{d_body}");
    let decided: Value = serde_json::from_str(&d_body).expect("parse decide response");
    assert_eq!(decided["session_allowed"], true);
    let stored_key = decided["session_allow_key"]
        .as_str()
        .expect("persisted scoped allow_key")
        .to_string();
    assert!(stored_key.starts_with("scoped:"), "unexpected stored key: {stored_key}");
    assert_eq!(decided["session_allow_label"], "opening Calculator");
    assert_eq!(decided["card"]["decision_note"], "Allowed for this chat");
    assert_eq!(decided["card"]["status"], "approved");

    assert!(turn.join().unwrap().0.starts_with("HTTP/1.1 200"));
    let (_, _, body) = http_get(addr, "/api/today");
    let today: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(today["approval_threads"], serde_json::json!([]));

    // GET session-allows for th-main lists the persisted scoped grant, while another thread stays empty.
    let (g_status, _, g_body) = http_get(addr, "/api/dots/eva/session-allows?thread_id=th-main");
    assert_eq!(g_status, "HTTP/1.1 200 OK", "{g_body}");
    let listed: Value = serde_json::from_str(&g_body).expect("parse session allows");
    let allows = listed["allows"].as_array().expect("allows array");
    assert_eq!(allows.len(), 1);
    assert_eq!(allows[0]["allow_key"], stored_key);
    assert_eq!(allows[0]["label"], "opening Calculator");
    assert!(allows[0]["created_at"].as_str().is_some_and(|s| !s.is_empty()));

    let (_, _, other_body) = http_get(addr, "/api/dots/eva/session-allows?thread_id=th-other");
    let other_listed: Value = serde_json::from_str(&other_body).expect("parse other thread allows");
    assert_eq!(other_listed["allows"].as_array().unwrap().len(), 0);

    // DELETE clears the session allow cleanly.
    let (del_status, _, del_body) = http_delete(
        addr,
        &format!("/api/dots/eva/session-allows?thread_id=th-main&allow_key={stored_key}"),
    );
    assert_eq!(del_status, "HTTP/1.1 200 OK", "{del_body}");
    let del_json: Value = serde_json::from_str(&del_body).expect("parse delete response");
    assert_eq!(del_json["ok"], true);
    assert_eq!(del_json["cleared"], 1);
    assert_eq!(del_json["allows"].as_array().unwrap().len(), 0);

    let (_, _, after_body) = http_get(addr, "/api/dots/eva/session-allows?thread_id=th-main");
    let after_json: Value = serde_json::from_str(&after_body).expect("parse after delete");
    assert_eq!(after_json["allows"].as_array().unwrap().len(), 0);

    handle.stop();
}

#[test]
fn session_allow_approval_ui_and_api_helpers() {
    let has_node = Command::new("node")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !has_node {
        return;
    }

    let handle = spawn_preview_ready(PreviewScenario::Default);
    let base_url = format!("http://{}", handle.addr());
    let web_ui_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("web/ui");

    let script = format!(
        r##"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const base = {base:?};
const serverBase = {server_base:?};
const load = (name) => import(pathToFileURL(base + "/" + name).href);

class MiniNode {{
  constructor(tag) {{
    this.tagName = tag;
    this.children = [];
    this.parentNode = null;
    this.attrs = new Map();
    this.listeners = new Map();
    this.className = "";
    this.textContent = "";
    this.id = "";
    this.disabled = false;
    this.hidden = false;
    this.type = "";
  }}
  append(...nodes) {{
    for (const n of nodes) {{
      if (!n) continue;
      if (n.tagName === "#fragment") {{
        for (const c of n.children) {{
          c.parentNode = this;
          this.children.push(c);
        }}
      }} else {{
        n.parentNode = this;
        this.children.push(n);
      }}
    }}
  }}
  setAttribute(k, v) {{
    const s = String(v);
    this.attrs.set(k, s);
    if (k === "id") this.id = s;
    if (k === "class") this.className = s;
  }}
  getAttribute(k) {{
    if (k === "id" && this.id) return this.id;
    if (k === "class" && this.className) return this.className;
    return this.attrs.has(k) ? this.attrs.get(k) : null;
  }}
  get childElementCount() {{ return this.children.length; }}
  addEventListener(ev, fn) {{
    if (!this.listeners.has(ev)) this.listeners.set(ev, []);
    this.listeners.get(ev).push(fn);
  }}
  click() {{
    const ev = {{ target: this, currentTarget: this, preventDefault() {{}} }};
    for (const fn of this.listeners.get("click") || []) fn(ev);
  }}
  findAll(pred, out = []) {{
    if (pred(this)) out.push(this);
    for (const c of this.children) {{
      if (c instanceof MiniNode) c.findAll(pred, out);
    }}
    return out;
  }}
  allText() {{
    let out = this.textContent || "";
    for (const c of this.children) {{
      if (c instanceof MiniNode) out += " " + c.allText();
    }}
    return out;
  }}
}}

globalThis.Node = MiniNode;
globalThis.document = {{
  createElement: (tag) => new MiniNode(String(tag).toUpperCase()),
  createDocumentFragment: () => new MiniNode("#fragment"),
  createTextNode: (t) => {{ const n = new MiniNode("#text"); n.textContent = String(t); return n; }},
  getElementById: () => null,
  querySelector: () => null,
}};

const captured = [];
const realFetch = globalThis.fetch;
globalThis.fetch = (input, init = {{}}) => {{
  const raw = typeof input === "string" ? input : input.url;
  if (raw.includes("/api/dots/old-daemon/session-allows")) {{
    return Promise.resolve(new Response(JSON.stringify({{ error: "Not found" }}), {{
      status: 404,
      headers: {{ "Content-Type": "application/json" }},
    }}));
  }}
  if (raw.startsWith("/api/approvals/mock-card/decide")) {{
    captured.push(JSON.parse(init.body));
    return Promise.resolve(new Response(JSON.stringify({{ ok: true, status: "approved", card: {{ id: "mock-card", status: "approved", decision_note: "Allowed for this chat" }} }}), {{
      status: 200,
      headers: {{ "Content-Type": "application/json" }},
    }}));
  }}
  const url = raw.startsWith("/") ? serverBase + raw : raw;
  return realFetch(url, init);
}};

const api = await load("api.js");
const chat = await load("view-chat.js");

// 1. decideApproval sends allow_session ONLY when opts.allowSession is true and decision === "approve".
await api.decideApproval("mock-card", "approve", "", null, {{ allowSession: true }});
await api.decideApproval("mock-card", "decline", "no", null, {{ allowSession: true }});
await api.decideApproval("mock-card", "approve");
assert.deepEqual(captured[0], {{ decision: "approve", allow_session: true }});
assert.deepEqual(captured[1], {{ decision: "decline", note: "no" }});
assert.deepEqual(captured[2], {{ decision: "approve" }});

// 2. fetchSessionAllows & clearSessionAllows gracefully handle 404 on older daemons and work against PreviewServer.
const oldFetch = await api.fetchSessionAllows("old-daemon", "th-1");
assert.deepEqual(oldFetch, {{ allows: [], unsupported: true }});
const oldClear = await api.clearSessionAllows("old-daemon", "th-1");
assert.equal(oldClear.unsupported, true);

const liveEmpty = await api.fetchSessionAllows("eva", "th-main");
assert.deepEqual(liveEmpty, {{ allows: [], unsupported: false }});

// 3. sessionAllowInfo handles both string and object payloads and rejects missing keys / non-harness cards.
const stringCard = {{
  id: "apr-blender-1",
  kind: "harness_tool",
  status: "pending",
  title: "Use Blender: Execute Python",
  body: "Run Blender script",
  action_payload_json: JSON.stringify({{
    tool: "use_plugin_tool",
    session_allow_key: "plugin:blender:execute_blender_code",
    session_allow_label: "Blender: Execute Python",
  }}),
}};
const objectCard = {{
  ...stringCard,
  id: "apr-blender-2",
  action_payload_json: {{
    tool: "use_plugin_tool",
    session_allow_key: "plugin:blender:execute_blender_code",
    session_allow_label: "Blender: Execute Python",
  }},
}};
const noKeyCard = {{
  id: "apr-shell-1",
  kind: "harness_tool",
  status: "pending",
  title: "Run a command",
  body: "Command:\nbash -lc 'echo hi'",
  action_payload_json: JSON.stringify({{ tool: "run_command", detail: "bash -lc 'echo hi'" }}),
}};
const scopedAppCard = {{
  id: "apr-scoped-app",
  kind: "harness_tool",
  status: "pending",
  title: "Open Calculator?",
  body: "Command:\nopen -a Calculator",
  action_payload_json: JSON.stringify({{
    tool: "run_command",
    command: "open -a Calculator",
    session_allow_key: "scoped",
    session_allow_label: "opening Calculator",
  }}),
}};
const scopedFolderCard = {{
  id: "apr-scoped-folder",
  kind: "harness_tool",
  status: "pending",
  title: "Change notes.txt",
  body: "File: notes.txt",
  action_payload_json: JSON.stringify({{
    tool: "write_file",
    session_allow_key: "scoped",
    session_allow_label: "file changes in /home/user/demo-repo",
  }}),
}};
const wbCard = {{
  id: "apr-wb-1",
  kind: "wb_approval",
  status: "pending",
  title: "Approve plan",
  body: "Plan",
  action_payload_json: JSON.stringify({{ session_allow_key: "should:ignore", session_allow_label: "ignored" }}),
}};
const rejectedCards = [
  noKeyCard,
  wbCard,
  ...["cmd:cargo", "cmd:rm", "tool:edit_file", "tool:write_file", "tool:send_file", "new_packages",
      "scoped:balanced:changes:scoped:v1:6170700043616c63756c61746f72"].map((badKey, idx) => ({{
    id: "apr-bad-" + idx,
    kind: "harness_tool",
    status: "pending",
    title: "Run a command?",
    body: "Command:\ncargo test",
    action_payload_json: JSON.stringify({{ tool: "run_command", session_allow_key: badKey, session_allow_label: "bad scope" }}),
  }})),
  {{
    id: "apr-scoped-empty-label",
    kind: "harness_tool",
    status: "pending",
    title: "Change notes.txt",
    body: "File: notes.txt",
    action_payload_json: JSON.stringify({{ tool: "write_file", session_allow_key: "scoped", session_allow_label: "" }}),
  }},
  {{
    id: "apr-robot-check",
    kind: "harness_tool",
    status: "pending",
    title: "Confirm you are here",
    body: "Check",
    action_payload_json: JSON.stringify({{
      tool: "screen_click",
      screen: {{ robot: "captcha" }},
      session_allow_key: "screen:click:example.com",
      session_allow_label: "clicks on example.com",
    }}),
  }},
];

assert.deepEqual(chat.sessionAllowInfo(stringCard), {{
  key: "plugin:blender:execute_blender_code",
  label: "Blender: Execute Python",
}});
assert.deepEqual(chat.sessionAllowInfo(objectCard), {{
  key: "plugin:blender:execute_blender_code",
  label: "Blender: Execute Python",
}});
assert.deepEqual(chat.sessionAllowInfo(scopedAppCard), {{
  key: "scoped",
  label: "opening Calculator",
}});
assert.deepEqual(chat.sessionAllowInfo(scopedFolderCard), {{
  key: "scoped",
  label: "file changes in /home/user/demo-repo",
}});
for (const bad of rejectedCards) {{
  assert.equal(chat.sessionAllowInfo(bad), null, "must reject " + bad.id);
}}

// 4. buildApprovalCard renders "Allow this kind for the session" with exact attributes & callback on eligible pending harness cards.
const decidedCalls = [];
for (const card of [stringCard, objectCard]) {{
  const dom = chat.buildApprovalCard(card, {{
    dots: [],
    decidingId: "",
    confirming: null,
    errorById: {{}},
    onRequestConfirm: () => {{}},
    onCancelConfirm: () => {{}},
    onConfirmDecide: (...args) => decidedCalls.push(args),
    inline: true,
  }});
  const sessionBtn = dom.findAll((n) => n.tagName === "BUTTON" && n.getAttribute("data-action") === "approve-session");
  assert.equal(sessionBtn.length, 1, "expected Allow this kind for the session button on " + card.id);
  const btn = sessionBtn[0];
  assert.equal(btn.className, "btn sm quiet approval-session-btn");
  assert.equal(btn.textContent, "Allow this kind for the session");
  assert.equal(btn.getAttribute("title"), "Allow Blender: Execute Python for the rest of this chat without asking again");
  assert.equal(btn.getAttribute("aria-label"), "Allow this kind for the session: Blender: Execute Python");
  btn.click();
}}
assert.deepEqual(decidedCalls[0], ["apr-blender-1", "approve", "", null, {{ allowSession: true }}]);
assert.deepEqual(decidedCalls[1], ["apr-blender-2", "approve", "", null, {{ allowSession: true }}]);

// 5. While deciding, ALL buttons are disabled.
const busyDom = chat.buildApprovalCard(stringCard, {{
  dots: [],
  decidingId: "apr-blender-1",
  decidingSession: true,
  confirming: null,
  errorById: {{}},
  onRequestConfirm: () => {{}},
  onCancelConfirm: () => {{}},
  onConfirmDecide: () => {{}},
  inline: true,
}});
const busyBtns = busyDom.findAll((n) => n.tagName === "BUTTON");
assert.equal(busyBtns.length, 3);
for (const b of busyBtns) assert.equal(b.disabled, true);

// 5b. Scoped cards render truthful scope, where, and duration using the daemon's public label only.
for (const [card, expectedLabel] of [[scopedAppCard, "opening Calculator"], [scopedFolderCard, "file changes in /home/user/demo-repo"]]) {{
  const dom = chat.buildApprovalCard(card, {{
    dots: [],
    decidingId: "",
    confirming: null,
    errorById: {{}},
    onRequestConfirm: () => {{}},
    onCancelConfirm: () => {{}},
    onConfirmDecide: () => {{}},
    inline: true,
  }});
  const sessionBtn = dom.findAll((n) => n.tagName === "BUTTON" && n.getAttribute("data-action") === "approve-session");
  assert.equal(sessionBtn.length, 1, "expected scoped session button on " + card.id);
  const text = dom.allText();
  assert.ok(text.includes(expectedLabel) && text.includes("in this chat") && text.includes("change mode, safety level, or project"), "untruthful scoped note: " + text);
  assert.ok(!text.includes("scoped:"), "scoped card leaked persisted grant ID");
  assert.equal(sessionBtn[0].getAttribute("aria-label"), "Allow this kind for the session: " + expectedLabel);
}}

// 6. Does NOT render Allow this kind for the session on cards without valid session_allow_key, legacy/forged keys, or non-harness cards.
for (const card of rejectedCards) {{
  const dom = chat.buildApprovalCard(card, {{
    dots: [],
    decidingId: "",
    confirming: null,
    errorById: {{}},
    onRequestConfirm: () => {{}},
    onCancelConfirm: () => {{}},
    onConfirmDecide: () => {{}},
    inline: true,
  }});
  const sessionBtns = dom.findAll((n) => n.tagName === "BUTTON" && n.getAttribute("data-action") === "approve-session");
  assert.equal(sessionBtns.length, 0, "must NOT render Allow this kind for the session on " + card.id);
}}

// 7. A decided card is gone. The step itself carries a small mark.
for (const status of ["approved", "denied"]) {{
  assert.equal(chat.buildApprovalCard({{ ...stringCard, status }}, {{ dots: [], confirming: null, errorById: {{}}, inline: true }}), null);
}}
const steps = chat.buildWhatEvaDid([{{ name: "run_command", summary: "Ran cargo test", allowed: true }}, {{ name: "run_command", summary: "Ran ls" }}], 0, []);
const marks = steps.findAll((n) => n.className === "allowed-mark");
assert.equal(marks.length, 1, "only the step that the person allowed has the mark");
assert.equal(marks[0].getAttribute("title") || marks[0].title, "You allowed this");
assert.ok(marks[0].allText().includes("You allowed this"), "a screen reader hears nothing");

// 8. buildSessionAllowsBar keeps scoped, plugin, and legacy listed grants readable & revocable without leaking persisted scoped IDs.
assert.equal(chat.buildSessionAllowsBar([]), null);
let resetCalled = 0;
const bar = chat.buildSessionAllowsBar(
  [
    {{ allow_key: "scoped:balanced:changes:scoped:v1:6170700043616c63756c61746f72", label: "opening Calculator", created_at: "2026-12-03T16:41:00Z" }},
    {{ allow_key: "scoped:balanced:changes:scoped:v1:deadbeef", label: "", created_at: "2026-12-03T16:41:01Z" }},
    {{ allow_key: "plugin:demo:list_items", label: "Demo: List items", created_at: "2026-12-03T16:41:02Z" }},
    {{ allow_key: "cmd:cargo", label: "cargo commands", created_at: "2026-12-03T16:41:03Z" }},
  ],
  {{ onReset: () => {{ resetCalled += 1; }} }},
);
assert.ok(bar, "expected session allows bar");
assert.ok(bar.allText().includes("4 tools allowed in this chat"));
assert.ok(bar.allText().includes("Reset"));
const resetBtn = bar.findAll((n) => n.tagName === "BUTTON")[0];
const tip = resetBtn.getAttribute("title") || "";
assert.ok(tip.includes("opening Calculator") && tip.includes("Demo: List items") && tip.includes("cargo commands"), "missing readable grant labels: " + tip);
assert.ok(!tip.includes("scoped:"), "tooltip leaked persisted scoped grant ID: " + tip);
resetBtn.click();
assert.equal(resetCalled, 1);
const reads = {{ allow_key: "scoped:demo:reads", label: "reads from Demo (channels, history, replies)" }};
const web = {{ allow_key: "scoped:demo:web", label: "web searches and public pages" }};
const single = {{ allow_key: "plugin:demo:list_items", label: "Demo: List items" }};
for (const grant of [reads, web]) {{
  assert.ok(chat.buildSessionAllowsBar([grant]).allText().includes("1 approval in this chat"));
  const mixed = chat.buildSessionAllowsBar([single, grant], {{ onReset() {{}} }});
  assert.ok(mixed.allText().includes("2 approvals in this chat"));
  assert.ok(mixed.allText().includes("Review"));
  const title = mixed.findAll(n => n.tagName === "BUTTON")[0].getAttribute("title");
  assert.ok(title.includes(grant.label) && title.includes(single.label) && !title.includes("scoped:"));
}}

// 9. "Allow everything" is only on a covered card of the open chat, and only when Eva offers it.
const pieces = await load("approval-session.js");
const offered = {{ offered: true, asking_off: false, allowed: [], allowed_count: 0, warning: "It can delete things.", never: "", boxes: [{{ id: "in_my_name", label: "Ask before paying", ticked: true }}] }};
const watch = {{ state: offered, busy: false, error: "", start() {{}}, end() {{}},
  isFor: (card) => card.thread_id === "thread-1", offered: () => watch.state.offered && !watch.state.asking_off, isOff: () => Boolean(watch.state.asking_off) }};
const everything = (payload, state = offered) => {{
  watch.state = state;
  const card = {{ ...objectCard, action_payload_json: JSON.stringify({{ tool: "run_command", command: "cd web && npm test", folder: "/home/user/demo-repo", why: "It runs a program.", ...payload }}) }};
  const dom = chat.buildApprovalCard(card, {{ dots: [], decidingId: "", confirming: null, errorById: {{}}, inline: true, asking: watch,
    onRequestConfirm() {{}}, onCancelConfirm() {{}}, onConfirmDecide() {{}} }});
  return {{ text: dom.allText(), found: dom.findAll((n) => n.tagName === "BUTTON" && n.getAttribute("data-action") === "allow-everything").length }};
}};
const shown = everything({{ covered: true, thread_id: "thread-1" }});
assert.equal(shown.found, 1);
for (const text of ["cd web && npm test", "It runs a program."]) assert.ok(shown.text.includes(text), text);
assert.equal(everything({{ covered: false, thread_id: "thread-1" }}).found, 0);
assert.equal(everything({{ covered: true, thread_id: "thread-2" }}).found, 0);
const refused = everything({{ covered: true, thread_id: "thread-1" }}, {{ ...offered, offered: false, reason: "This computer is at the Safe level." }});
assert.equal(refused.found, 0);
assert.ok(refused.text.includes("This computer is at the Safe level."));

// 10. After the first yes there is no second warning, and the boxes go along as they stand.
const presses = [];
watch.state = {{ ...offered, confirmed: true }};
const again = pieces.allowAllButton(watch, {{ onYes: (boxes) => presses.push(boxes) }});
assert.equal(again.getAttribute("aria-haspopup"), null);
again.click();
assert.deepEqual(presses, [{{ in_my_name: true }}]);

// 11. The mode of the message box says that everything is allowed, with its two groups, the way back
// and what ran without a question.
const {{ chatModes, modeButton }} = await load("box-mode.js");
const mode = (more = {{}}) => modeButton({{ id: "mode", options: chatModes(""), value: "smart", watch, onPick() {{}}, onPlan() {{}}, ...more }});
const rows = (button) => button.list.entries().filter((row) => row && row !== "-");
const names = (button) => rows(button).map((row) => row.text).join();
watch.state = {{ ...offered, boxes: [] }};
assert.equal(mode().text, "Smart");
assert.equal(names(mode()), "Smart,Accept edits,Allow everything,More");
assert.deepEqual(rows(mode()).at(-1).more.entries().map((row) => row.text), ["Ask for everything", "Ask for changes"]);
assert.equal(names(mode({{ value: "ask" }})), "Smart,Accept edits,Ask for changes,Allow everything,More");
assert.equal(names(mode({{ options: chatModes("").slice(0, 2) }})), "Ask for everything,Ask for changes");
watch.state = {{ ...offered, offered: false, asking_off: true, boxes: [{{ id: "deletes", label: "Delete outside the project", ticked: true }}],
  allowed_count: 14, allowed: [{{ tool: "run_command", what: "cargo test", at: "2026-12-22T12:00:00Z" }}] }};
assert.equal(mode().text, "Allow everything");
assert.equal(names(mode()), "Smart,Accept edits,Allow everything,More,Turn off,Ran without a question");
assert.deepEqual(rows(mode()).filter((row) => row.checked).map((row) => row.id), ["everything"]);
assert.equal(rows(mode())[2].boxes[0].text, "Delete outside the project");
assert.equal(rows(mode())[5].note, "14");
assert.deepEqual(rows(mode())[5].more.entries().map((row) => row.text), ["cargo test", "And 13 earlier ones"]);
assert.equal(mode({{ plan: true }}).text, "Plan first");

// 12. The keys answer only from the card itself, never while the person writes or answers the second question.
const key = (name, inField = false, more = {{}}) => {{
  const target = {{ closest: () => (inField ? {{}} : null) }};
  return pieces.answerKey({{ key: name, target, currentTarget: target, ...more }});
}};
assert.deepEqual(["a", "s", "d", "Enter", "x"].map((name) => key(name)), ["once", "kind", "deny", "once", ""]);
assert.equal(key("a", true), "");
assert.equal(key("a", false, {{ metaKey: true }}), "");

console.log("SESSION_ALLOW_UNIT_OK");
"##,
        base = web_ui_dir.to_string_lossy(),
        server_base = base_url,
    );

    let out = Command::new("node")
        .arg("--input-type=module")
        .arg("-e")
        .arg(&script)
        .output()
        .expect("run node session allow checks");
    handle.stop();

    assert!(
        out.status.success(),
        "session allow node checks failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("SESSION_ALLOW_UNIT_OK"),
        "expected SESSION_ALLOW_UNIT_OK output"
    );
}

#[test]
fn session_allow_approval_flow_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping session_allow_approval_flow_in_headless_browser: no headless browser installed");
        return;
    };

    let driver = r##"
    const byId = (id) => document.getElementById(id);
    const decideRequests = [];
    const deleteAllowRequests = [];
    const origFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
      const url = typeof input === "string" ? input : (input && input.url) || "";
      const method = (init && init.method ? init.method : "GET").toUpperCase();
      if (method === "POST" && url.endsWith("/decide") && init && init.body) {
        try { decideRequests.push({ url, body: JSON.parse(init.body) }); } catch (_err) {}
      }
      if (method === "DELETE" && url.includes("/session-allows")) {
        deleteAllowRequests.push(url);
      }
      return origFetch(input, init);
    };
    const noOverflow = (step) => {
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push(step + ": horizontal overflow " + document.documentElement.scrollWidth + " > " + window.innerWidth);
      }
    };

    // 1. Non-harness approval card (wb_approval) must NOT show "Allow this kind for the session"
    const wbCard = await waitForState(
      () => byId("chat-input") && document.querySelector('.approval-card[data-approval-id="apr-20261203-01"]'),
      "initial wb_approval card",
    );
    if (wbCard && wbCard.querySelector('[data-action="approve-session"]')) {
      issues.push("wb_approval card must not render Allow this kind for the session");
    }
    noOverflow("initial chat");

    // 2. Pending harness_tool card WITHOUT session_allow_key (raw shell) must NOT show "Allow this kind for the session"
    const sendPrompt = (msg) => {
      const input = byId("chat-input");
      input.value = msg;
      input.dispatchEvent(new Event("input", { bubbles: true }));
      byId("chat-send-btn")?.click();
    };

    await waitForState(() => byId("chat-send-btn")?.disabled === false, "ready to request approval");
    sendPrompt("Run raw shell command that needs approval and wait");
    const noSessionSel = '.approval-card.is-inline[data-approval-id="apr-harness-nosession-01"][data-approval-status="pending"]';
    const noSessionCard = await waitForState(() => document.querySelector(noSessionSel), "raw shell card");
    if (noSessionCard) {
      if (noSessionCard.querySelector('[data-action="approve-session"]')) {
        issues.push("raw shell harness_tool card must NOT render Allow this kind for the session");
      }
      noOverflow("raw shell card pending");
      const approveBtn = Array.from(noSessionCard.querySelectorAll("button"))
        .find((b) => b.textContent.trim() === "Allow once");
      approveBtn?.click();
      await waitForState(
        () => {
          return !document.querySelector('.approval-card[data-approval-id="apr-harness-nosession-01"]') && byId("chat-send-btn");
        },
        "raw shell turn finished",
      );
    }

    // 3. General command (cargo test) must NOT offer a command-wide repeat permission.
    sendPrompt("Run check that needs approval and wait");
    const cmdSel = '.approval-card.is-inline[data-approval-id="apr-harness-wait-01"][data-approval-status="pending"]';
    const cmdCard = await waitForState(() => document.querySelector(cmdSel), "general cargo command card");
    if (cmdCard) {
      if (cmdCard.querySelector('[data-action="approve-session"]')) {
        issues.push("general cargo command must NOT render Allow this kind for the session");
      }
      const approveBtn = Array.from(cmdCard.querySelectorAll("button"))
        .find((b) => b.textContent.trim() === "Allow once");
      approveBtn?.click();
      await waitForState(
        () => !document.querySelector('.approval-card[data-approval-id="apr-harness-wait-01"]') && byId("chat-send-btn"),
        "cargo command turn finished",
      );
    }

    // 4. Scoped safe app card WITH session_allow_key = "scoped" shows "Allow this kind for the session",
    //    sends allow_session: true only, is gone after the answer, and the 1-click Reset chip says what counts from now on.
    decideRequests.length = 0;
    sendPrompt("Open Calculator and wait for approval");
    const scopedSel = '.approval-card.is-inline[data-approval-id="apr-harness-scoped-01"][data-approval-status="pending"]';
    const scopedCard = await waitForState(() => document.querySelector(scopedSel), "scoped app harness_tool card");
    if (scopedCard) {
      if (scopedCard.textContent.includes("scoped:")) {
        issues.push("scoped approval card leaked persisted grant ID");
      }
      const sessionBtn = scopedCard.querySelector('button[data-action="approve-session"]');
      if (!sessionBtn) {
        issues.push("missing Allow this kind for the session button on pending scoped app card");
      } else {
        if (!sessionBtn.classList.contains("btn") || !sessionBtn.classList.contains("sm") || !sessionBtn.classList.contains("quiet") || !sessionBtn.classList.contains("approval-session-btn")) {
          issues.push("unexpected Allow this kind for the session classes: " + sessionBtn.className);
        }
        if (sessionBtn.textContent.trim() !== "Allow this kind for the session") {
          issues.push("unexpected button label: " + sessionBtn.textContent);
        }
        if (sessionBtn.getAttribute("title") !== "Allow only opening Calculator in this chat until you reset it or change mode, safety level, or project") {
          issues.push("unexpected button title: " + sessionBtn.getAttribute("title"));
        }
        if (sessionBtn.getAttribute("aria-label") !== "Allow this kind for the session: opening Calculator") {
          issues.push("unexpected aria-label: " + sessionBtn.getAttribute("aria-label"));
        }
        noOverflow("scoped app card pending with Allow this kind for the session");

        sessionBtn.click();
        const card = '.approval-card[data-approval-id="apr-harness-scoped-01"]';
        await waitForState(() => decideRequests.length && !document.querySelector(card), "the answered card is gone");
        if (decideRequests.length !== 1 || decideRequests[0].body.decision !== "approve" || decideRequests[0].body.allow_session !== true || Object.keys(decideRequests[0].body).length !== 2) {
          issues.push("expected exact allow_session: true decide body, got: " + JSON.stringify(decideRequests));
        }

        // Wait for turn to finish and verify session-allows Reset chip, without a card that comes back
        const resetBtn = await waitForState(
          () => byId("chat-send-btn") && byId("chat-session-allows-reset"),
          "turn settled and session allows chip displayed",
        );
        if (document.querySelector(card)) issues.push("the answered card came back after the turn");
        if (resetBtn) {
          const chipText = resetBtn.textContent || "";
          if (!chipText.includes("1 tool allowed in this chat") || !chipText.includes("Reset")) {
            issues.push("unexpected session allows chip text: " + chipText);
          }
          if ((resetBtn.getAttribute("title") || "").includes("scoped:")) {
            issues.push("session allows chip title leaked persisted grant ID");
          }
          noOverflow("session allows chip visible");

          resetBtn.click();
          await waitForState(() => !byId("chat-session-allows-reset"), "session allows chip cleared");
          if (!deleteAllowRequests.length) {
            issues.push("clicking Reset did not send DELETE /session-allows");
          }
          noOverflow("after resetting session allows");
        }
      }
    }
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/",
        "/session-allow-flow.js",
        driver,
        "session-allow-flow-result",
        &[("1280,800", false), ("390,844", true)],
        20000,
    );
}

#[test]
fn csp_and_anti_slop_craft_rules() {
    for path in eva_web::asset_paths() {
        if path.starts_with("ui/") && path.ends_with(".js") {
            let src = std::str::from_utf8(eva_web::asset(path).expect(path).bytes)
                .expect("utf-8 js");
            for forbidden in [
                ".style.",
                "cssText",
                "style=",
                "innerHTML",
                "outerHTML",
                "insertAdjacentHTML",
                "document.write",
            ] {
                assert!(
                    !src.contains(forbidden),
                    "strict CSP violation in {path}: must not contain `{forbidden}`"
                );
            }
        }
    }

    let html = std::str::from_utf8(eva_web::asset("index.html").expect("index.html").bytes)
        .expect("utf-8 index.html");
    assert!(
        !html.contains("style="),
        "index.html must not contain inline style= attributes"
    );

    for css_path in [
        "css/rail.css",
        "css/shell.css",
        "css/chat.css",
        "css/work.css",
        "css/factories.css",
        "css/projects.css",
        "css/today.css",
        "css/studio.css",
        "css/agents.css",
        "css/pet.css",
    ] {
        let css = std::str::from_utf8(eva_web::asset(css_path).expect(css_path).bytes)
            .expect("utf-8 css");
        assert!(
            !css.contains("gradient("),
            "anti-AI-slop rule: {css_path} must not use CSS gradients"
        );
        for (idx, line) in css.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.starts_with("/*") || trimmed.starts_with('*') {
                continue;
            }
            // No hex colors outside css/tokens.css
            let bytes = trimmed.as_bytes();
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'#' {
                    let prev_ok = i == 0 || matches!(bytes[i - 1], b' ' | b':' | b',' | b'(');
                    let hex_len = bytes[i + 1..]
                        .iter()
                        .take_while(|b| b.is_ascii_hexdigit())
                        .count();
                    if prev_ok && matches!(hex_len, 3 | 4 | 6 | 8) {
                        let after_ok = i + 1 + hex_len >= bytes.len()
                            || !bytes[i + 1 + hex_len].is_ascii_alphanumeric();
                        assert!(
                            !after_ok,
                            "{css_path}:{} uses raw hex color outside tokens.css: {trimmed}",
                            idx + 1
                        );
                    }
                }
                i += 1;
            }
            // No raw pixel font-size declarations (must use --text-* tokens)
            if let Some(rest) = trimmed.strip_prefix("font-size:") {
                let val = rest.trim().trim_end_matches(';').trim();
                assert!(
                    !val.ends_with("px"),
                    "{css_path}:{} uses raw px font-size ({val}); use a --text-* token",
                    idx + 1
                );
            }
        }
    }
}

#[test]
fn keyboard_question_nav_and_chat_stop_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!(
            "Skipping keyboard_question_nav_and_chat_stop_in_headless_browser: no headless browser installed"
        );
        return;
    };

    // 1. Verify POST /api/dots/eva/stop in preview returns ok: true
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();
    let (status, _, body) = http_post(addr, "/api/dots/eva/stop", r#"{"thread_id":"th-morning"}"#);
    assert!(status.contains("200"), "POST /api/dots/eva/stop returned {status}: {body}");
    let stop_json: Value = serde_json::from_str(&body).expect("valid stop JSON");
    assert_eq!(stop_json["ok"], true);
    assert_eq!(stop_json["dot_id"], "eva");
    assert_eq!(stop_json["thread_id"], "th-morning");
    handle.stop();

    // 2. Verify keyboard question navigation (ArrowDown, 1-9, o, Enter) + Chat Stop POST /api/dots/eva/stop
    let driver = r##"
    const stopCalls = [];
    const origFetch = window.fetch.bind(window);
    window.fetch = (input, init) => {
      const url = typeof input === "string" ? input : (input && input.url) || "";
      const method = (init && init.method ? init.method : "GET").toUpperCase();
      if (method === "POST" && url.includes("/api/dots/") && url.endsWith("/stop")) {
        stopCalls.push(url);
      }
      return origFetch(input, init);
    };

    // Mount buildChoiceQuestionCard directly and exercise ArrowDown, 1-9, o, and Enter keys
    const { buildChoiceQuestionCard } = await import("/ui/components.js");
    let submitted = null;
    const card = buildChoiceQuestionCard({
      id: "kb-test",
      title: "Choose build target",
      message: "Which target should run?",
      options: ["Unit tests", "Integration tests", "Full workspace"],
      allowCustom: true,
      onSubmit: (ans) => { submitted = ans; },
    });
    document.body.append(card);
    const radios = Array.from(card.querySelectorAll("input.question-option-input"));
    if (radios.length < 3) {
      issues.push("expected at least 3 choice inputs, got " + radios.length);
    } else {
      radios[0].focus();
      radios[0].dispatchEvent(new KeyboardEvent("keydown", { key: "2", bubbles: true, cancelable: true }));
      if (!radios[1].checked) issues.push("pressing 2 did not select option 2");
      radios[1].dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
      if (!radios[2].checked) issues.push("pressing ArrowDown did not advance to option 3");
      radios[2].dispatchEvent(new KeyboardEvent("keydown", { key: "o", bubbles: true, cancelable: true }));
      const otherInput = card.querySelector(".question-other-input");
      if (!otherInput || document.activeElement !== otherInput) {
        issues.push("pressing o did not focus custom text input");
      }
      radios[2].focus();
      radios[2].dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      if (submitted !== "Full workspace") {
        issues.push("pressing Enter submitted unexpected answer: " + JSON.stringify(submitted));
      }
    }
    card.remove();

    // Send a waiting prompt in Chat, click Stop, and confirm POST /api/dots/eva/stop was called
    await waitForState(() => document.getElementById("chat-input"), "chat input ready");
    const input = document.getElementById("chat-input");
    input.value = "Run check that needs approval and wait";
    input.dispatchEvent(new Event("input", { bubbles: true }));
    await waitForState(() => document.getElementById("chat-send-btn")?.disabled === false, "agent and account ready");
    if (document.getElementById("chat-input")?.value !== "Run check that needs approval and wait") {
      issues.push("approval prompt lost during account check");
    }
    document.getElementById("chat-send-btn")?.click();
    const stopBtn = await waitForState(() => document.getElementById("chat-stop-btn"), "stop button visible");
    stopBtn?.click();
    await waitForState(() => Boolean(document.getElementById("chat-send-btn")), "chat returned to idle after stop");
    if (!stopCalls.length) {
      issues.push("clicking Stop did not invoke POST /api/dots/{id}/stop");
    }

    // Check g w / g b / g c space keyboard shortcuts
    document.body.focus();
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "g", bubbles: true }));
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "w", bubbles: true }));
    await waitForState(() => window.location.hash === "#/work", "g w jumped to Work");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "g", bubbles: true }));
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "b", bubbles: true }));
    await waitForState(() => window.location.hash === "#/factories", "g b jumped to Build");
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "g", bubbles: true }));
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "c", bubbles: true }));
    await waitForState(() => window.location.hash === "#/", "g c jumped to Chat");

    if (document.documentElement.scrollWidth > window.innerWidth + 1) {
      issues.push("horizontal overflow at " + window.innerWidth + ": " + document.documentElement.scrollWidth);
    }
"##;

    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/",
        "/kb-question-stop.js",
        driver,
        "kb-question-stop-result",
        &[("1280,800", false), ("375,667", false), ("320,640", true)],
        20000,
    );
}

#[test]
fn watch_factory_demo_steers_only_example_sessions_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping the factory demo test: no headless browser installed");
        return;
    };

    let driver = r##"
    const original = window.fetch;
    window.fetch = (input, init) => {
      const url = new URL(input.url || input, location.href);
      const method = (init?.method || input.method || "GET").toUpperCase();
      const discovery = url.pathname.startsWith("/api/local/watch");
      const action = /^\/api\/(local\/(terminal|work-sessions)|runs)\b/.test(url.pathname)
        && method !== "GET" && method !== "HEAD";
      if (discovery || action) {
        issues.push("demo attempted " + method + " " + url.pathname);
        return Promise.reject(new Error("demo cannot use active sessions"));
      }
      return original.call(window, input, init);
    };
    const desks = () => [...document.querySelectorAll(".watch-view .wf-row")];
    const button = text => [...document.querySelectorAll(".watch-view button")]
      .find(node => node.textContent.trim() === text && !node.disabled);
    const click = async text => {
      const target = await waitForState(() => button(text), text, 4000);
      if (!target) throw new Error("Missing " + text);
      target.click();
    };
    const selected = (i, state) => {
      const row = desks()[i];
      return row?.getAttribute("aria-pressed") === "true" && row.dataset.state === state;
    };
    try {
      await click("Pause demo");
      const { projectRows, handoff, relayCard } = await import("/ui/watch-sources.js");
      const project = { id: "p", folder: "/demo/app" };
      const projects = [project, { id: "sub", folder: "/demo/app/sub" },
        { id: "hidden", folder: "/demo/app/private", shown: false }];
      const history = folder => projectRows(project, projects, {}, {}, {},
        { folder, sessions: [{ id: "saved" }] });
      for (const folder of ["/demo/app", "/demo/app/src"]) {
        const rows = history(folder);
        if (rows.length !== 1 || rows[0].cwd !== folder) issues.push("lost project history " + folder);
      }
      const excluded = [undefined, "/demo/app-old", "/demo/app/sub", "/demo/app/private/src"];
      for (const folder of excluded) {
        if (history(folder).length) issues.push("out-of-scope history " + folder);
      }
      const outside = projectRows(project, projects, {}, {}, { folder: project.folder,
        sessions: [...excluded, "/demo/app/src"].map((cwd, id) => ({ id, cwd, pid: id + 1 })) }, {});
      if (outside.length !== 1 || outside[0].cwd !== "/demo/app/src") {
        issues.push("outside sessions must have a working directory owned by this project");
      }
      const message = reply_to => handoff({ state: "helper_message", text: "Ready",
        detail: { from: "Tester", to: "Builder", message_id: "m2", reply_to } });
      const reply = message("m1"), plain = message(null);
      const card = relayCard(reply);
      if (reply.kind !== "answer" || reply.reply !== true || !card.textContent.includes("Reply")
          || card.querySelector(".wf-emote")?.textContent !== "↩") issues.push("unmarked explicit reply");
      if (plain.kind !== "message" || plain.reply || relayCard(plain).textContent.includes("Reply")) {
        issues.push("an unthreaded message was labelled as a reply");
      }
      const floor = document.querySelector(".watch-view canvas");
      if (!floor || !floor.clientWidth || !floor.clientHeight) issues.push("missing factory floor");
      if (desks().length !== 6 || !selected(0, "active") || !button("Play demo")) {
        issues.push("expected a paused simulation with six desks and the first task running");
      }
      const relay = () => document.querySelector(".wf-conversation .wf-relay");
      if (relay()?.dataset.kind !== "question") issues.push("expected a question first");
      await click("Next step");
      if (relay()?.dataset.kind !== "answer") issues.push("missing answer");
      await click("Next step");
      await click("Next step");
      if (relay()?.dataset.kind !== "advice" || !relay().textContent.includes("Advisor")) {
        issues.push("expected an attributed advisor note");
      }
      await click("Reset");
      await click("Pause demo");
      const prompt = document.querySelector(".wf-composer input");
      prompt.value = "Keep the original date format.";
      prompt.dispatchEvent(new Event("input", { bubbles: true }));
      await click("Steer");
      if (!document.querySelector(".wf-lines").textContent.includes("Keep the original date format.")) {
        issues.push("steering did not reach the simulated transcript");
      }
      await click("Interrupt");
      if (!selected(0, "active")) issues.push("interrupted before confirmation");
      await click("Confirm interrupt");
      if (!selected(0, "idle")) issues.push("interrupt did not pause the first task");
      await click("Resume example");
      if (!selected(0, "active")) issues.push("resume did not restart the first task");

      desks()[1].click();
      if (!selected(1, "waiting")) issues.push("expected a review checkpoint on desk two");
      await click("Approve example");
      const stage = document.querySelector('.wf-stages [data-state="active"]');
      if (!selected(1, "active") || stage?.textContent !== "Verify" || desks()[0].dataset.state !== "active") {
        issues.push("approval must advance only the review task to Verify");
      }
      await click("Reset");
      if (!selected(0, "active") || desks()[1].dataset.state !== "waiting" || !button("Pause demo")) {
        issues.push("reset must restore the starting selection, checkpoint and playback");
      }
      if (document.documentElement.scrollWidth > window.innerWidth + 1) {
        issues.push("factory overflow at " + window.innerWidth);
      }
    } finally {
      window.fetch = original;
    }
    location.hash = "#/";
    await waitForState(() => !document.querySelector(".watch-view") && document.getElementById("chat-input"),
      "return to Chat after leaving the factory");
"##;

    run_headless_driver(
        browser_bin,
        "#/watch-factory?demo=1",
        "/watch-factory-demo.js",
        driver,
        "watch-factory-demo-result",
        &[("1280,800", false), ("375,667", true)],
        20000,
    );
}

#[test]
fn today_routes_requests_and_waiting_runs_separately_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping the Today browser test: no test browser installed");
        return;
    };
    let driver = r##"
    const $ = sel => document.querySelector(sel);
    const check = (v, msg) => { if (!v) issues.push(msg); };
    const ago = minutes => new Date(Date.now() - minutes * 60000).toISOString();
    const first = ago(18);
    const empty = { pending: 0, approval_threads: [], needs_you: [], question_threads: [], sessions: [], runs: [] };
    const waiting = [
      { id: "paused", state: "waiting", status: "paused", stage: "build", harness: "omp", updated_at: ago(5) },
      { id: "queued", state: "running", status: "queued", stage: "intake" },
      { id: "older", state: "waiting", stage: "gate" },
      { id: "another", state: "waiting", status: "paused" },
    ];
    let data = {
      ...empty,
      sessions: [{ id: "demo", project_name: "Notes", harness: "codex", status: "needs_you", live: true }],
      needs_you: [
        { session_id: "demo", kind: "question", created_at: ago(3) },
        { session_id: "demo", kind: "approval", created_at: first },
        { session_id: "outside/page", kind: "question", harness: "omp", created_at: "unknown" },
      ],
      runs: [
        ...waiting,
        { id: "answer", state: "waiting", status: "needs_input", stage: "build" },
        { id: "approve", state: "waiting", status: "awaiting_approval", stage: "spec_review" },
        { id: "active", state: "running", stage: "build", updated_at: ago(2) },
        { id: "old", state: "failed", status: "blocked", updated_at: ago(32) },
        { id: "latest", state: "done", updated_at: ago(1) },
      ]
    };
    const original = window.fetch;
    await waitForState(() => $('.today[aria-busy="false"]'), "first check");
    window.fetch = (input, init = {}) => {
      const path = new URL(input.url || input, location.href).pathname;
      check((init.method || input.method || "GET") === "GET", "unexpected write");
      check(!["/api/today/details","/api/runs","/api/approvals","/api/overview"].includes(path), "extra request");
      return path === "/api/today" ? Promise.resolve(Response.json(data)) : original(input, init);
    };
    const refresh = async () => {
      $("#refresh-btn").click();
      await waitForState(() => $('.today[aria-busy="false"]'), "refreshed");
    };
    try {
      await refresh();
      check(document.querySelectorAll(".td-requests .td-row").length === 4, "miscounted request destinations");
      const work = $('.td-requests [data-item="work-demo"]');
      check(work.textContent.includes("Codex") && work.querySelector("time")?.dateTime === first, "lost oldest request");
      const extra = $('.td-requests [href="#/work/s/outside%2Fpage"]');
      check(extra?.textContent.includes("Answer") && !extra.querySelector("time"), "missing request outside session list");
      check($('.td-requests [href="#/runs/answer"]').textContent.includes("Answer"), "input needs a reply");
      check($('.td-requests [href="#/runs/approve"]').textContent.includes("Review"), "approval needs review");
      check($(".td-waiting").textContent.includes("Paused") && $(".td-waiting").textContent.includes("Queued")
        && $('.td-waiting [href="#/runs/older"]'), "misrouted waiting status");
      check($(".td-feed a")?.hash === "#/runs/active" && document.querySelectorAll(".td-feed a").length === 1,
        "inactive work reported as running");
      const more = $(".td-waiting .td-expand");
      more.focus();
      more.click();
      check(document.activeElement.getAttribute("aria-expanded") === "true", "lost keyboard expansion");
      $('.td-waiting [href="#/runs/another"]').focus();
      await refresh();
      check(document.activeElement.hash === "#/runs/another", "lost focus on a waiting run");
      const recent = $(".td-tabs button[data-issues]");
      check(recent?.getAttribute("aria-label")?.includes("1 failed or blocked run"), "missing problem count");
      recent.click();
      check($(".td-feed a").hash === "#/runs/latest" && $(".td-feed").textContent.includes("Held back"), "history order");
      check($("#main-content").scrollWidth <= $("#main-content").clientWidth + 1, "overflow");
      data = { ...empty, runs: waiting };
      await refresh();
      check(!$(".td-tabs button[data-issues]") && !$(".td-requests .td-row"), "old decisions survived refresh");
      data = { ...empty, runs: null };
      await refresh();
      check($(".td-waiting").hidden && !$(".today time") && $(".td-notice").textContent.includes("local runs"),
        "stale waiting work after unavailable refresh");
    } finally { window.fetch = original; }
    "##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/today-triage.js",
        driver,
        "today-triage-result",
        &[("1280,900", false), ("320,720", true)],
        5000,
    );
}

#[test]
fn today_opens_the_right_review_without_launching_work_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("Skipping the Today browser test: no test browser installed");
        return;
    };
    let driver = r##"
    const $ = sel => document.querySelector(sel);
    const check = (v, msg) => { if (!v) issues.push(msg); };
    const ready = () => $('.today[aria-busy="false"] .td-queue .td-row');
    const original = window.fetch;
    const calls = [];
    let fake, pending, ledger;
    window.fetch = (input, init = {}) => {
      const url = new URL(input.url || input, location.href);
      const method = String(init.method || input.method || "GET").toUpperCase();
      if (url.pathname.startsWith("/api/")) calls.push(method + " " + url.pathname);
      if (url.pathname === "/api/today" && fake) return fake(init);
      if (url.pathname === "/api/local/proofs" && ledger) return ledger();
      return original.call(window, input, init);
    };
    const reply = (v, status=200) => Promise.resolve(new Response(JSON.stringify(v), {
      status, headers: { "Content-Type": "application/json" }
    }));
    const refresh = async () => {
      $("#refresh-btn").click();
      await waitForState(() => $('.today[aria-busy="false"]'), "refresh finished");
    };
    const choose = name => [...document.querySelectorAll(".td-tabs button")].find(b => b.textContent === name).click();
    try {
      await waitForState(ready, "requests");
      check(document.body.dataset.page === "today" && $("#header-title").textContent === "Today", "missing Today page chrome");
      check($("#main-content").scrollWidth <= $("#main-content").clientWidth + 1, "overflow");
      check($(".td-queue").textContent.includes("1 question · 1 approval"), "did not group Work requests");
      check($(".td-queue").textContent.includes("2 questions"), "missing chat questions");
      check($(".td-queue").textContent.includes("Plan review"), "missing waiting run");
      check($(".td-queue a[href='#/work/s/ws_demo1']"), "wrong session link");
      check($(".td-feed").textContent.includes("Working"), "missing active work");
      check(!$(".today").textContent.includes("Which environment"), "raw question text in dashboard");
      check(/^\d+ things need you\. /.test($(".td-now").textContent), "no summary of what needs the person: " + $(".td-now").textContent);
      await waitForState(() => $(".td-agent"), "your agents");
      const team = [...document.querySelectorAll(".td-agent")].map(n => n.textContent);
      check(team[0].includes("Eva") && team[0].includes("Needs your OK on 1 thing") && team[1].includes("Next: Morning briefing"),
        "agents that need you or act soon come first: " + team.join(" | "));
      check(team.some(t => t.includes("No chats yet. Say hello to")), "an unused agent invites a first chat");
      check($(".today a[href='#/templates/bug-to-regression']"), "missing bug recipe");
      check($(".today a[href='#/watch-factory?demo=1']"), "missing demo");
      $(".td-pin").click();
      check(localStorage.getItem("eva.start") === "today", "start preference missing");
      $(".td-pin").click();
      check(localStorage.getItem("eva.start") === null, "could not restore Chat");
      const first = $(".td-queue .td-row");
      first.focus();
      await refresh();
      check(document.activeElement.dataset.item === first.dataset.item, "lost focus on refresh");
      choose("Recent");
      check($(".td-feed").textContent.includes("Failed"), "missing failed run");
      check(!calls.some(s => s.includes("/today/details")), "read expensive details too early");
      choose("Proofs");
      await waitForState(() => $(".td-feed").textContent.includes("Unproven"), "proofs");
      const proofUrl = $(".td-feed a")?.hash;
      choose("Routines");
      await waitForState(() => $(".td-feed").textContent.includes("Morning briefing"), "routine");
      check(calls.filter(s => s.includes("/today/details")).length === 1, "duplicate details");
      check(!calls.some(s => !s.startsWith("GET ") || /approvals|overview|work-sessions|\/runs|\/wb/.test(s)),
        "side effects in overview " + JSON.stringify(calls));
      check(proofUrl?.startsWith("#/factories?focus=proofs&proof="), "missing proof target");
      location.hash = proofUrl;
      await waitForState(() => $('.proof-card[open][data-proof-id="proof-demo-verified"]'), "proof opened");
      // Build can still have yesterday's proof list when a new result arrives.
      // Delay its replacement so the old ledger cannot satisfy the new link.
      location.hash = "#/today";
      await waitForState(ready, "back to Today with a cached ledger");
      let finish;
      ledger = () => new Promise(resolve => { finish = resolve; });
      location.hash = "#/factories?focus=proofs&proof=new-result";
      await waitForState(() => finish, "refreshing the ledger");
      finish(reply({ proofs: [{ id: "new-result", run_id: "new-run", status: "verified" }] }));
      await waitForState(() => $('.proof-card[open][data-proof-id="new-result"]'), "new proof opened");
      ledger = null;
      location.hash = "#/today";
      await waitForState(ready, "returned to Today");
      $(".td-queue button").click();
      await waitForState(() => location.hash === "#/chat/eva/th-morning" && $("#main-content").textContent.includes("Which environment"), "chat question opened");
      location.hash = "#/today";
      await waitForState(ready, "returned from Chat");
      const empty = { pending:0, needs_you:[], question_threads:[], sessions:[], runs:[], custom_routines_enabled:false };
      fake = () => reply({ ...empty, pending:1, approval_threads:[{dot_id:"eva", thread_id:"outside-first-page", count:1}] });
      await refresh();
      check($(".td-queue").querySelectorAll(".td-row").length === 1, "counted a tool request twice");
      check($(".td-queue button").textContent.includes("tool approval"), "wrong review action");
      const wrapped = window.fetch;
      window.fetch = (input, init = {}) => {
        const url = new URL(input.url || input, location.href);
        if (url.pathname === "/api/approvals") return reply({approvals:[
          {id:"test-card", status:"pending", kind:"harness_tool", source_dot:"eva", title:"Check this tool",
           action_payload_json: JSON.stringify({thread_id:"outside-first-page", tool:"run_command", detail:"cargo test"})}
        ]});
        if (url.pathname === "/api/dots/eva/activity" && url.searchParams.get("thread_id") === "outside-first-page") {
          return reply({running:true, activity:{state:"approval", approval_id:"test-card"}});
        }
        return wrapped(input, init);
      };
      $(".td-queue button").click();
      await waitForState(() => $('.chat-thread [data-approval-id="test-card"]'), "tool opened in its chat");
      check(!$("#chat-approvals"), "tool approval shown as a general action");
      window.fetch = wrapped;
      location.hash = "#/today";
      await waitForState(ready, "returned after reviewing a tool");
      fake = () => reply(empty);
      await refresh();
      check($(".td-needs").hidden && !$(".td-requests").textContent, "said twice that nothing waits");
      check($(".td-now").textContent === "All quiet. Nothing needs you.", "quiet summary: " + $(".td-now").textContent);
      fake = () => reply({ ...empty, runs: [{id:"review", state:"waiting"}] });
      await refresh();
      check(!$(".td-waiting").hidden && $(".td-waiting").textContent.includes("1 local run"), "missing waiting run count");
      fake = () => reply({ ...empty, runs: [{id:"review", state:"done"}] });
      await refresh();
      check($(".td-waiting").hidden, "stale run count");
      choose("Routines");
      check($(".td-feed").textContent.includes("switched off"), "disabled schedule");
      await waitForState(() => $('.today[aria-busy="false"]'), "finished details");
      fake = () => reply({ ...empty, runs: null, sessions:[{id:"opaque/x", status:"running", live:true, project_name:"<i>demo</i>"}] });
      choose("Live");
      await refresh();
      check($(".td-notice").textContent.includes("local runs"), "partial state");
      check(!$(".td-needs").hidden && $(".td-queue").textContent.includes("available sources"), "unavailable seen as clear");
      check(!$(".td-now").textContent, "summary while a source is missing");
      check(!$(".td-feed i") && $(".td-feed").textContent.includes("<i>demo</i>"), "name parsed as markup");
      check($(".td-feed a").hash === "#/work/s/opaque%2Fx", "unescaped id");
      fake = () => reply({ error: "internal message" }, 503);
      await refresh();
      check($(".td-status").textContent === "Unavailable", "offline not noticed");
      check(!$(".today").textContent.includes("internal message") && !$(".td-feed .td-row"), "leaked error or stale data");
      fake = init => new Promise(resolve => {
        pending = init.signal;
        pending.addEventListener("abort", () => resolve(reply(empty)), {once:true});
      });
      $("#refresh-btn").click();
      await waitForState(() => pending, "request in flight");
      location.hash = "#/templates/meeting-actions";
      await waitForState(() => $("#template-input-notes"), "recipe after pending refresh");
      check(pending.aborted && !$(".today"), "request outlived page");
      check(location.hash === "#/templates/meeting-actions", "stale navigation");
      fake = null;
      location.hash = "#/today";
      await waitForState(() => ready() && !$("#chat-threads-badge").hidden, "before expiry");
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true }));
      await waitForState(() => $("#cmd-palette").open, "search opened before expiry");
      check($("#cmd-palette").open && !$("#chat-threads-badge").hidden, "missing active session");
      calls.length = 0;
      fake = () => reply({error:"sign in"}, 401);
      $("#refresh-btn").click();
      await waitForState(() => !$("#signin-view").hidden, "sign in after expiry");
      check(!$("dialog[open]") && document.activeElement === $("#signin-token"), "blocked sign-in");
      check(!$("#cmd-palette-list").textContent, "retained quick jump entries");
      check(!$("#one-list").textContent, "retained list entries");
      const badge = $("#chat-threads-badge");
      check(badge.hidden && !badge.textContent, "stale badge chat-threads");
      check(calls.every(path => path.startsWith("GET ")), "sent a command after expiry");
      // Older requests can return 401 after another sign-in has succeeded.
      // Each request must fail, but the new session must stay signed in.
      const api = await import("/ui/api.js");
      const delayed = [];
      window.fetch = () => new Promise(resolve => delayed.push(() => resolve(reply({}, 401))));
      const denied = Promise.allSettled([
        api.request("/api/today"),
        api.streamChat("eva", {message:"check"}),
        api.streamWorkSessionEvents("sample"),
        api.fetchArtifactDataUrl("/api/files/artifact?path=sample"),
      ]);
      check(delayed.length === 4, "did not intercept all requests");
      window.fetch = wrapped;
      fake = null;
      $("#signin-token").value = "sample-session-for-preview";
      $("#signin-submit").click();
      await waitForState(ready, "signed in again");
      delayed.forEach(finish => finish());
      const results = await denied;
      check(results.every(r => r.status === "rejected" && r.reason.unauthorized), "accepted a rejected response");
      check($("#signin-view").hidden && ready() && api.hasToken(), "late response ended a newer session");
      api.clearToken();
    } finally {
      window.fetch = original;
      localStorage.removeItem("eva.start");
    }
    "##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/today-review.js",
        driver,
        "today-review-result",
        &[("1280,900", false), ("390,844", true)],
        5000,
    );
}

#[test]
fn preview_factory_run_binds_the_reviewed_recipe_revision() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();
    let factory = "/api/local/factories/demo-app";
    let (_, _, raw) = http_get(addr, factory);
    let detail: Value = serde_json::from_str(&raw).expect("factory detail");
    let revision = detail["recipe_revision"].as_str().expect("recipe revision");
    assert_eq!(revision.len(), 64);
    assert_eq!(detail["active_runs"], serde_json::json!([]));
    let payload = serde_json::json!({
        "task": "Check the example", "dry_run": true, "expected_recipe_revision": revision,
    });
    let path = format!("{factory}/run");
    let (status, _, _) = http_post(addr, &path, &payload.to_string());
    assert!(status.contains("200 OK"), "{status}");
    let (status, _, _) = http_put(addr, &format!("{factory}/level"), r#"{"level":"assisted"}"#);
    assert!(status.contains("200 OK"), "{status}");
    let (status, _, raw) = http_post(addr, &path, &payload.to_string());
    assert!(status.contains("409 Conflict"), "{status}");
    let body: Value = serde_json::from_str(&raw).expect("conflict");
    assert_eq!(body["code"], "recipe_changed");
    handle.stop();
}

#[test]
fn factory_task_launch_pins_target_shows_active_records_and_rejects_stale_results() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!("skipping headless factories test: no chromium/chrome binary in PATH");
        return;
    };
    let driver = r##"
    const q = (s) => document.querySelector(s);
    const list = "#factories-list";
    const field = "#factory-run-task-input";
    const dry = "#factory-run-dry-run";
    const send = 'form.factory-subpanel button[type="submit"]';
    const choose = (name) => q('[data-action="run-task"][data-factory="' + name + '"]').click();
    const open = (name) => q('[data-factory-name="' + name + '"]');
    const edit = (value) => {
      q(field).value = value;
      q(field).dispatchEvent(new Event("input", { bubbles: true }));
    };
    const check = (v, why) => { if (!v) throw new Error(why); };
    const wait = (fn, why) => waitForState(fn, why, 3000);
    const switchTo = (name) => Array.from(document.querySelectorAll(".machine-switcher button"))
      .find((button) => button.textContent === name).click();
    const local = (name) => ({
      name, version: 1, folder: "/home/user/" + name, worker: "review", level: "guarded", checks: ["cargo test"], checks_proven: true,
    });
    const first = local("notes");
    const second = local("calendar");
    const remote = { ...first, machine: "build-box", folder: "/home/user/other-copy" };
    const json = (v, status = 200) =>
      new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
    const nativeFetch = window.fetch;
    const posts = [];
    let release, response, detail, active = [], revision = "a".repeat(64), detailCount = 0;
    let latest;
    const failed = { id: "run-1700000000000-1", status: "failed", finished_at: "2023-11-14T22:15:00Z" };
    const result = () => q(".factory-latest-result");
    let deletes = 0;
    const base = "/api/local/factories";
    window.fetch = async (target, options = {}) => {
      const { pathname, searchParams } = new URL(target, location.href);
      if (pathname === base) {
        const scope = searchParams.get("machine");
        const factories = scope === "build-box" ? [remote] : scope === "all" ? [first, remote, second] : [first, second];
        return json({ factories, machines: ["build-box"] });
      }
      if (!pathname.startsWith(base + "/")) return nativeFetch(target, options);
      const [name, action] = pathname.slice(base.length + 1).split("/");
      const recipe = name === first.name ? first : second;
      if (action === "run" && options.method === "POST") {
        posts.push({ name, ...JSON.parse(options.body) });
        return response ? response() : new Promise((ok) => { release = ok; });
      }
      if (options.method === "DELETE") {
        deletes++;
        return json({ code: "factory_active", active_run_id: "run-532", error: "In use" }, 409);
      }
      detailCount++;
      return detail ? detail(recipe) : json({ recipe, recipe_revision: revision, active_runs: active, latest_result: latest });
    };
    location.hash = "#/factories";
    await wait(() => open("notes"), "factory list");
    const buttonReady = () => q(send) && !q(send).disabled;
    const activity = ".factory-activity";
    const refresh = "#factory-tasks-refresh";
    const submit = async () => { await wait(buttonReady, "reviewed setup"); q(send).click(); };
    const seen = (text) => q("form.factory-subpanel")?.textContent.includes(text);
    const settle = () => new Promise((ok) => requestAnimationFrame(() => requestAnimationFrame(ok)));
    switchTo("All machines");
    await wait(() => q(list)?.textContent.includes("build-box"), "same-name remote");
    choose("notes");
    check(document.querySelectorAll(field).length === 1, "same-name remote duplicated local task form");
    edit("Add notes coverage");
    await submit();
    check(posts.length === 1 && posts[0].name === "notes" && posts[0].expected_recipe_revision === revision &&
      posts[0].dry_run && q(field).disabled && q(dry).disabled, "submitted one pinned preview, controls held");
    choose("calendar");
    edit("Review reminder settings");
    release(json({ name: "notes", dry_run: true, command_line: "old target output" }));
    await settle();
    check(!open("calendar").textContent.includes("old target output") && q(field).value === "Review reminder settings",
      "late notes preview displayed under calendar");
    await wait(buttonReady, "calendar ready");
    check(seen("No active tasks recorded") && seen(second.folder), "known empty ledger and local destination");
    check(!result(), "missing history must not imply a completed command");
    latest = failed;
    q(refresh).click();
    await wait(buttonReady, "read the latest result");
    check(open("calendar").textContent.includes("Setup checks proven") &&
      result()?.textContent.includes(failed.id) && result().textContent.includes("Command failed") &&
      result().textContent.includes("before retrying") && result().querySelector("time")?.dateTime === failed.finished_at,
      "missing failed factory command or recovery step");
    let late;
    detail = () => new Promise((ok) => { late = ok; });
    q(refresh).click();
    check(!result(), "previous result retained while checking");
    detail = null;
    latest = undefined;
    choose("notes");
    await wait(buttonReady, "reopened notes");
    late(json({ recipe: second, active_runs: [], latest_result: failed, recipe_revision: "b".repeat(64) }));
    await settle();
    check(seen(first.folder) && !seen(second.folder) && buttonReady(), "stale detail must not change the new target");
    check(!result(), "late result from another factory");
    latest = { ...failed, status: "finished", id: "run-1700000000001-2" };
    const existing = {
      id: "run-184", status: "running", task_summary: "Check headings <b>unchanged</b>",
      started_at: new Date(Date.now() - 150000).toISOString(), worker: "docs",
    };
    active = [existing, { ...existing, id: "run-205", worker: null, task_summary: "x".repeat(100) }];
    q(refresh).click();
    await wait(() => q('[data-active-id="run-205"]'), "active tasks");
    check(!q(activity + " b") && seen(existing.task_summary) && seen("Worker profile docs") &&
      seen("Worker profile unknown") && seen("Started") && seen("at refresh") &&
      !q(activity + " a"), "activity text, captured profile, time and distinct record IDs");
    check(result()?.textContent.includes(latest.id) && result().textContent.includes("Command finished") &&
      !result().querySelector(".ok, a") && !result().textContent.includes(failed.id),
      "command outcome must coexist with active work without linking to a Workbench run or claiming verification");
    check(q(activity).scrollWidth <= q(activity).clientWidth + 1 && document.documentElement.scrollWidth <= innerWidth + 1,
      "active tasks overflow");
    for (const invalid of [{ status: "running" }, { id: "other text" }, { finished_at: "" }]) {
      latest = { ...failed, ...invalid };
      q(refresh).click();
      await wait(buttonReady, "invalid terminal record");
      check(!result(), "invalid record reported as a result");
    }
    latest = undefined;
    edit("  Check headings  ");
    q(dry).click();
    response = () => json({ code: "task_in_progress", active_run_id: "run-184", error: "Already running" }, 409);
    await submit();
    await wait(() => q('[data-active-id="run-184"][data-conflict]'), "exact conflicting record");
    check(posts.length === 2 && !posts[1].dry_run && posts[1].task === "Check headings" &&
      posts[1].expected_recipe_revision === revision && seen("No second run started") && q(send).disabled &&
      q(field).value.trim() === posts[1].task,
      "no duplicate or automatic retry");
    edit("Check headings ");
    check(q(send).disabled && q("[data-conflict]"), "outer space still describes the same claimed task");
    active = [];
    q(field).focus();
    edit("Other task");
    check(!seen("No second run started") && !q("[data-conflict]") && document.activeElement === q(field),
      "edited task clears stale status without losing focus");
    response = () => json({ code: "limit_reached", error: "Daily limit reached." }, 429);
    await submit();
    await wait(() => buttonReady() && seen("Daily limit reached"), "separate capacity error");
    check(!seen("No second run started"), "capacity does not imply a duplicate");
    response = () => json({ name: first.name, dry_run: false, exit_code: 3, stderr: "Check failed." });
    await submit();
    await wait(() => q("form.factory-subpanel .notice.danger") && seen("exit code 3"), "command failed despite HTTP 200");
    check(!q("form.factory-subpanel .notice.ok"), "failed command cannot be green");
    await wait(buttonReady, "post-run refresh");
    response = () => json({ code: "recipe_changed", error: "Changed" }, 409);
    await submit();
    await wait(() => q("#factory-tasks-review"), "stale revision refused");
    check(q(send).disabled && posts.length === 5 && !q(".factory-output-pre"), "stale recipe never resubmits");
    revision = "b".repeat(64);
    q("#factory-tasks-review").click();
    await wait(buttonReady, "new review");
    check(q(dry).checked && q(field).value === "Other task", "new review requires explicit run and keeps draft");
    response = () => json({ name: first.name, dry_run: true, command_line: "preview output" });
    await submit();
    await wait(() => seen("preview output"), "preview on new revision");
    check(posts[5].expected_recipe_revision === revision, "only new revision sent after review");
    revision = undefined;
    q(refresh).click();
    await wait(() => q("#factory-tasks-review"), "support disappeared");
    check(q(send).disabled && !seen("preview output") && posts.length === 6, "a missing revision cannot cause fallback");

    // A genuinely older local host can still preview. An explicit real start rechecks first.
    active = undefined;
    choose("calendar");
    await wait(buttonReady, "legacy target");
    check(seen("Activity unavailable") && !seen("No active tasks recorded"), "unknown is never empty");
    edit("Review reminders");
    response = () => json({ name: second.name, dry_run: true, command_line: "legacy preview" });
    await submit();
    await wait(() => seen("legacy preview"), "legacy preview");
    q(dry).click();
    check(q(send).textContent.includes("Recheck") && seen("older host"), "legacy limitation visible");
    const reads = detailCount;
    response = () => json({ name: second.name, dry_run: false, exit_code: 0 });
    await submit();
    await wait(() => buttonReady() && seen("exit code 0"), "confirmed legacy result");
    check(posts.length === 8 && posts[6].dry_run && !posts[7].dry_run && !("expected_recipe_revision" in posts[7]) && detailCount >= reads + 2,
      "explicit legacy recheck and completion refresh");
    response = () => json({ code: "run_failed", error: "Uncertain result" }, 502);
    await submit();
    await wait(() => buttonReady() && seen("worker output before starting again"), "ambiguous result");
    check(posts.length === 9 && !seen("exit code 0"), "ambiguous run is not a success or retry");
    detail = (recipe) => json({ recipe: { ...recipe, folder: "/home/user/replaced" } });
    await submit();
    await wait(() => q("#factory-tasks-review"), "changed destination");
    check(posts.length === 9 && q(send).disabled, "changed legacy destination never launched");
    detail = null;
    detail = (recipe) => json({ recipe, recipe_revision: "bad", active_runs: [] });
    choose("notes");
    await wait(() => seen("Could not check"), "invalid revision");
    check(q(send).disabled, "invalid revision cannot be treated as an older server");
    const clickAction = (name) => q('[data-factory="calendar"][data-action="' + name + '"]').click();
    clickAction("delete-factory");
    clickAction("confirm-delete-factory");
    await wait(() => open("calendar")?.textContent.includes("Delete blocked by run-532"), "active deletion conflict");
    check(deletes === 1, "delete conflict did not retry");
    switchTo("build-box");
    await wait(() => open("notes")?.textContent.includes("build-box"), "remote listing");
    check(!q(field) && !q('[data-action="run-task"]') && !q("[data-level-panel]"), "remote remains read-only");
"##;
    run_headless_driver_for_scenario(
        browser_bin,
        PreviewScenario::Default,
        "#/today",
        "/factory-task-test.js",
        driver,
        "factory-task-result",
        &[("1280,800", false), ("375,812", true), ("320,640", false)],
        8000,
    );
}

#[test]
fn redesign_features_and_preview_endpoints_work_end_to_end() {
    // 1. Humanized UI labels: zero legacy robotic headings anywhere in embedded UI scripts.
    for path in eva_web::asset_paths() {
        if !path.starts_with("ui/") {
            continue;
        }
        let text = std::str::from_utf8(eva_web::asset(path).unwrap().bytes).expect("utf-8");
        for forbidden in [
            "\"Who answers\"",
            "\"Who answers in Chat\"",
            "\"Models Eva uses, in order\"",
            "\"Who does the work for new runs\"",
        ] {
            assert!(
                !text.contains(forbidden),
                "{path} should use humanized copy instead of {forbidden}"
            );
        }
    }

    // 2. Verify Mode Switcher, the one Models page with the pages behind it, 4-step Factory Studio, and Settings Memory opt-in UI markers.
    let index_html = std::str::from_utf8(eva_web::asset("index.html").unwrap().bytes).unwrap();
    assert!(index_html.contains("id=\"mode-switcher-btn\""));
    assert!(index_html.contains("id=\"rail-collapse-btn\""));
    let view_models_js = std::str::from_utf8(eva_web::asset("ui/view-models.js").unwrap().bytes).unwrap();
    for expected in ["Agent programs", "Local models", "modelLibrary", "modelsOverview", "openAddProviderWizard"] {
        assert!(view_models_js.contains(expected), "view-models.js missing {expected}");
    }
    let overview_js = std::str::from_utf8(eva_web::asset("ui/models-overview.js").unwrap().bytes).unwrap();
    for expected in ["Default model", "Accounts", "Advanced", "#/models?tab=agents", "models-transfer"] {
        assert!(overview_js.contains(expected), "models-overview.js missing {expected}");
    }
    let view_factories_js = std::str::from_utf8(eva_web::asset("ui/view-factories.js").unwrap().bytes).unwrap();
    for expected in [
        r#"["Choose a folder", "Purpose and checks", "Run settings", "Review and confirm"]"#,
        r#""Step " + stepNum + " of " + steps.length"#,
        "factory-wizard-steps",
        r#""aria-current": "step""#,
        "factories-tabs",
        "mountEmbeddedWatch",
    ] {
        assert!(view_factories_js.contains(expected), "view-factories.js missing {expected}");
    }
    let view_settings_js = std::str::from_utf8(eva_web::asset("ui/view-settings.js").unwrap().bytes).unwrap();
    assert!(view_settings_js.contains("id: \"settings-memory-panel\""));
    assert!(view_settings_js.contains("Memory & Best Practices"));

    // 3. PreviewServer smoke tests for v0.20.0 API mocks & privacy defaults.
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    let (status, _, body) = http_get(addr, "/api/local/model-router");
    assert!(status.contains("200 OK"), "model-router status: {status}");
    let router: Value = serde_json::from_str(&body).unwrap();
    assert!(router["routes"].as_array().is_some_and(|r| !r.is_empty()));

    let (status, _, _) = http_put(
        addr,
        "/api/local/model-router/default",
        r#"{"kind":"vendor_profile","id":"vp_preview_codex"}"#,
    );
    assert!(status.contains("200 OK"), "set router default: {status}");

    let (status, _, body) = http_get(addr, "/api/local/harness-defaults");
    assert!(status.contains("200 OK"));
    let hd: Value = serde_json::from_str(&body).unwrap();
    assert!(hd["machines"].as_array().is_some_and(|m| !m.is_empty()));

    let (status, _, _) = http_put(
        addr,
        "/api/local/harness-defaults",
        r#"{"machine":"local","harness":"codex","default_model":"gpt-5.3-codex"}"#,
    );
    assert!(status.contains("400 Bad Request"));
    let (status, _, _) = http_put(
        addr,
        "/api/local/harness-defaults",
        r#"{"machine":"gpu-box","harness":"omp","default_preset":"default"}"#,
    );
    assert!(status.contains("400 Bad Request"));
    let (status, _, _) = http_put(
        addr,
        "/api/local/harness-defaults",
        r#"{"machine":"local","harness":"omp","default_preset":"default"}"#,
    );
    assert!(status.contains("200 OK"));

    let (status, _, body) = http_post(addr, "/api/local/harnesses/install-batteries", r#"{"harness":"freehand"}"#);
    assert!(status.contains("200 OK"));
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["ok"], true);

    let (status, _, _) = http_get(addr, "/api/local/engine");
    assert!(status.contains("200 OK"));
    let (status, _, body) = http_post(addr, "/api/local/engine/install", "{}");
    assert!(status.contains("202 Accepted"));
    let job_id = serde_json::from_str::<Value>(&body).unwrap()["job_id"].as_str().unwrap().to_string();
    let (status, _, _) = http_get(addr, &format!("/api/local/engine/jobs/{job_id}"));
    assert!(status.contains("200 OK"));

    let (status, _, body) = http_post(
        addr,
        "/api/local/factories/plan",
        r#"{"folder":"/home/user/demo-repo","purpose":"Run unit tests on branches","planner_model":"vertex-main"}"#,
    );
    assert!(status.contains("200 OK"), "factory plan: {status}");
    let plan: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(plan["suggested_level"], "guarded");
    assert_eq!(plan["model_called"], false);
    assert_eq!(plan["planning_method"], "folder_inspection");
    assert_eq!(plan["check_evidence"], serde_json::json!(["Cargo.toml"]));
    assert_eq!(plan["suggested_checks"], serde_json::json!(["cargo test"]));

    // Memory defaults MUST all start false (strict opt-in).
    let (status, _, body) = http_get(addr, "/api/local/memory/config");
    assert!(status.contains("200 OK"));
    let mem_cfg: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(mem_cfg["global_memory_enabled"], false);
    assert_eq!(mem_cfg["folder_memory_default"], false);
    assert_eq!(mem_cfg["auto_best_practices"], false);
    assert_eq!(mem_cfg["carry_harness_settings"], false);

    // Reject secrets in memory entries and allow valid ones.
    let (status, _, _) = http_post(
        addr,
        "/api/local/memory/entries",
        r#"{"scope_id":"global","kind":"decision","title":"Bad","body":"sk-1234567890abcdef"}"#,
    );
    assert!(status.contains("400 Bad Request"));
    let (status, _, body) = http_post(
        addr,
        "/api/local/memory/entries",
        r#"{"scope_id":"global","kind":"decision","title":"Single thread","body":"Run tests sequentially."}"#,
    );
    assert!(status.contains("201 Created"));
    let entry_id = serde_json::from_str::<Value>(&body).unwrap()["entry"]["id"].as_str().unwrap().to_string();
    let (status, _, _) = http_post(addr, &format!("/api/local/memory/entries/{entry_id}/rate"), r#"{"helpful":true}"#);
    assert!(status.contains("200 OK"));
    let (status, _, _) = http_delete(addr, &format!("/api/local/memory/entries/{entry_id}"));
    assert!(status.contains("200 OK"));

    // Pasted-secret guard asset and preview secret endpoints.
    let (status, _, body) = http_get(addr, "/ui/secrets.js");
    assert!(status.contains("200 OK"), "ui/secrets.js status: {status}");
    assert!(body.contains("attachPastedSecretGuard"));

    let (status, _, body) = http_get(addr, "/api/local/secrets/config");
    assert!(status.contains("200 OK"), "secrets config get status: {status}");
    let sec_cfg: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sec_cfg["mode"], "auto");
    assert_eq!(sec_cfg["restore_in_tools"], true);

    let fake_google = concat!("AIza", "SyPreviewTestKey1234567890abcd");
    let obf_req = serde_json::json!({ "text": format!("Deploy with {fake_google}") }).to_string();
    let (status, _, body) = http_post(addr, "/api/local/secrets/obfuscate", &obf_req);
    assert!(status.contains("200 OK"), "secrets obfuscate status: {status}");
    let obf: Value = serde_json::from_str(&body).unwrap();
    assert!(!obf["text"].as_str().unwrap_or("").contains(fake_google));
    assert!(obf["text"].as_str().unwrap_or("").contains("$$GOOGLE_KEY_"));
    assert_eq!(obf["detections"].as_array().map(|d| d.len()), Some(1));
    assert_eq!(obf["vaulted_count"], 1);

    let (status, _, body) = http_put(
        addr,
        "/api/local/secrets/config",
        r#"{"mode":"off","restore_in_tools":false}"#,
    );
    assert!(status.contains("200 OK"));
    let sec_off: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sec_off["mode"], "off");
    assert_eq!(sec_off["restore_in_tools"], false);

    let (status, _, body) = http_post(addr, "/api/local/secrets/obfuscate", &obf_req);
    assert!(status.contains("200 OK"));
    let obf_off: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(obf_off["detections"].as_array().map(|d| d.len()), Some(0));

    let (status, _, _) = http_put(
        addr,
        "/api/local/secrets/config",
        r#"{"mode":"auto","restore_in_tools":true}"#,
    );
    assert!(status.contains("200 OK"));

    let (status, _, body) = http_delete(addr, "/api/local/secrets/vault");
    assert!(status.contains("200 OK"));
    let cleared: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(cleared["vaulted_count"], 0);

    let mem_bad_req = serde_json::json!({
        "scope_id": "global",
        "kind": "decision",
        "title": "Bad Google key",
        "body": fake_google
    })
    .to_string();
    let (status, _, _) = http_post(addr, "/api/local/memory/entries", &mem_bad_req);
    assert!(status.contains("400 Bad Request"));

    // Cross-harness shared provider endpoints + OAuth callback relay + Memory global scope sync + SSH folders + UI markers.
    let add_sp = serde_json::json!({
        "label": "OpenRouter Preview",
        "provider": "openrouter",
        "model": "deepseek/deepseek-v4.1-flash-1214",
        "reasoning_effort": "max",
        "set_default": true
    });
    for field in ["api_key", "code", "base_url"] {
        let mut private = add_sp.clone();
        private[field] = serde_json::json!("unsupported");
        let (status, _, _) = http_post(addr, "/api/local/model-router/provider", &private.to_string());
        assert!(status.contains("400 Bad Request"), "preview accepted {field}");
    }
    let (status, _, body) = http_post(addr, "/api/local/model-router/provider", &add_sp.to_string());
    assert!(status.contains("201 Created"), "add shared provider status: {status}");
    let sp_res: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sp_res["preset_id"], "openrouter/deepseek/deepseek-v4.1-flash-1214:max");
    let sp_id = sp_res["id"].as_str().unwrap().to_string();

    let (status, _, body) = http_get(addr, "/api/local/model-router");
    assert!(status.contains("200 OK"));
    let router2: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(router2["active_default"]["kind"], "shared_provider");
    assert_eq!(router2["active_default"]["id"], sp_id);

    let (status, _, body) = http_get(addr, "/api/local/harness-defaults");
    assert!(status.contains("200 OK"));
    let hd2: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        hd2["defaults"]["local"]["omp"]["default_model"],
        "openrouter/deepseek/deepseek-v4.1-flash-1214:max"
    );

    let (status, _, _) = http_delete(addr, &format!("/api/local/model-router/provider/{sp_id}"));
    assert!(status.contains("200 OK"));

    let (status, _, _) = http_post(
        addr,
        "/api/local/oauth/relay-callback",
        r#"{"url":"http://localhost:1455/auth/callback?code=sample_code&state=sample_state"}"#,
    );
    assert!(status.contains("403 Forbidden"));

    let (status, _, _) = http_put(
        addr,
        "/api/local/memory/config",
        r#"{"global_memory_enabled":true,"folder_memory_default":true,"auto_best_practices":true,"carry_harness_settings":true}"#,
    );
    assert!(status.contains("200 OK"));
    let (status, _, body) = http_get(addr, "/api/local/memory/scopes");
    assert!(status.contains("200 OK"));
    let sc: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(sc["scopes"][0]["id"], "global");
    assert_eq!(sc["scopes"][0]["enabled"], true);

    let (status, _, body) = http_get(addr, "/api/local/folders?machine=gpu-box");
    assert!(status.contains("200 OK"), "remote folders preview status: {status}");
    let rf: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(rf["machine"], "gpu-box");
    assert!(rf["folders"].as_array().is_some_and(|f| !f.is_empty()));

    let settings_js = std::str::from_utf8(eva_web::asset("ui/view-settings.js").unwrap().bytes).unwrap();
    assert!(settings_js.contains("memory-browse-folder-btn"));
    let work_js = std::str::from_utf8(eva_web::asset("ui/view-work.js").unwrap().bytes).unwrap();
    assert!(work_js.contains("work-launcher-grid"));

    handle.stop();
}

#[test]
fn preview_shared_model_persists_chat_and_work_account_identity() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();
    let (status, _, _) = http_post(addr, "/api/preview/shared-model", "{}");
    assert!(status.contains("200 OK"), "{status}");
    let get = |path| -> Value {
        let (status, _, body) = http_get(addr, path);
        assert!(status.contains("200 OK"), "{path}: {status}");
        serde_json::from_str(&body).unwrap()
    };
    let account = "shared:studio-router";
    for path in ["/api/local/presets", "/api/local/model-connections"] {
        let report = get(path);
        assert_eq!(report["model_connections"][0]["id"], account);
        assert_eq!(report["model_connections"][0]["model"], "demo/coder");
        assert_eq!(report["default_harnesses"]["eva"]["preset"], "lane:studio-router");
        assert_eq!(report["default_harnesses"]["omp"]["model_connection"], account);
        assert!(report["default_harnesses"]["codex"].is_null());
    }
    let body = serde_json::json!({
        "message":"Hello","thread_id":"preview-example","chat_engine":"omp",
        "route":{"agent":"omp","profile_id":account,"confirm_history":false}
    });
    let (status, _, reply) = http_post(addr, "/api/dots/eva/chat/routed", &body.to_string());
    assert!(status.contains("200 OK"));
    assert_eq!(serde_json::from_str::<Value>(&reply).unwrap()["reply"]["model_used"], "demo/coder");
    let history = get("/api/dots/eva/messages?thread_id=preview-example");
    assert_eq!(history["messages"][0]["route_profile"], account);
    let start = serde_json::json!({
        "project_id":"p_notes","harness":"omp","model_connection":account,
        "preset":"default","trust_mode":"strict"
    });
    let (status, _, result) = http_post(addr, "/api/local/work-sessions", &start.to_string());
    assert!(status.contains("201 Created"), "{result}");
    assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["session"]["model_connection"], account);
    let (status, _, _) = http_delete(addr, "/api/local/model-router/provider/studio-router");
    assert!(status.contains("200 OK"));
    let defaults = get("/api/local/harness-defaults");
    assert!(defaults["defaults"]["local"]["omp"].is_null());
}

#[test]
fn preview_patch_provider_and_categorized_catalog() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    // Create an OpenRouter account initially set to openrouter/free.
    let (status, _, body) = http_post(
        addr,
        "/api/preview/openrouter-account",
        r#"{"label":"Federated Free","model":"openrouter/free","reasoning_effort":"auto","set_default":true}"#,
    );
    assert!(status.contains("201 Created"), "seed free openrouter: {status} {body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    let full_id = created["id"].as_str().unwrap().to_string();
    let bare_id = full_id.strip_prefix("shared:").unwrap();

    // Check additive active_summary & catalog fields on /api/local/model-router.
    let (status, _, body) = http_get(addr, "/api/local/model-router");
    assert!(status.contains("200 OK"));
    let router: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(router["active_summary"]["chat"]["model"], "openrouter/free");
    assert_eq!(router["active_summary"]["chat"]["category"], "federated_api");
    assert!(router["active_summary"]["fallback_order"].as_array().is_some_and(|a| !a.is_empty()));
    assert!(router["catalog"].as_array().is_some_and(|items| {
        items.iter().any(|c| c["kind"] == "omp_model" && c["category"] == "subscription")
            && items.iter().any(|c| c["kind"] == "detected_cli" && c["auth_source"] == "existing_subscription")
            && items.iter().any(|c| c["kind"] == "shared_provider" && c["free_only"] == true)
    }));

    // Paid child model is rejected while parent is openrouter/free.
    let (status, _, _) = http_post(
        addr,
        &format!("/api/local/model-router/provider/{bare_id}/models"),
        r#"{"label":"Paid Child","model":"demo/pro","reasoning_effort":"high"}"#,
    );
    assert!(status.contains("400 Bad Request"));

    // PATCH upgrades parent to openrouter/auto (xhigh) and unlocks paid child models.
    let (status, _, body) = http_request(
        addr,
        "PATCH",
        &format!("/api/local/model-router/provider/{bare_id}"),
        Some(r#"{"model":"openrouter/auto","reasoning_effort":"xhigh"}"#),
    );
    assert!(status.contains("200 OK"), "patch provider: {status} {body}");
    let patched: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(patched["ok"], true);
    assert_eq!(patched["model"], "openrouter/auto");
    assert_eq!(patched["reasoning_effort"], "xhigh");
    assert_eq!(patched["preset_id"], "openrouter/auto:xhigh");
    assert_eq!(patched["free_only"], false);

    // Now attaching a non-free child model succeeds.
    let (status, _, _) = http_post(
        addr,
        &format!("/api/local/model-router/provider/{bare_id}/models"),
        r#"{"label":"Paid Child","model":"demo/pro","reasoning_effort":"high"}"#,
    );
    assert!(status.contains("201 Created"), "child after unlock: {status}");

    // Downgrading parent back to :free while a paid child is attached returns 409 paid_models_attached.
    let (status, _, body) = http_request(
        addr,
        "PATCH",
        &format!("/api/local/model-router/provider/{bare_id}"),
        Some(r#"{"model":"openrouter/free","reasoning_effort":"auto"}"#),
    );
    assert!(status.contains("409 Conflict"), "downgrade with paid child: {status} {body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["code"], "paid_models_attached");

    // Duplicate model against attached child returns 409 duplicate_model.
    let (status, _, body) = http_request(
        addr,
        "PATCH",
        &format!("/api/local/model-router/provider/{bare_id}"),
        Some(r#"{"model":"demo/pro","reasoning_effort":"high"}"#),
    );
    assert!(status.contains("409 Conflict"), "duplicate model: {status} {body}");
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap()["code"], "duplicate_model");

    // Unknown id returns 404.
    let (status, _, _) = http_request(
        addr,
        "PATCH",
        "/api/local/model-router/provider/nonexistent",
        Some(r#"{"model":"openrouter/auto","reasoning_effort":"auto"}"#),
    );
    assert!(status.contains("404 Not Found"));
    handle.stop();
}
