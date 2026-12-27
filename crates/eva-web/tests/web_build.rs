#![forbid(unsafe_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::{PreviewHandle, PreviewScenario, PreviewServer};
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

fn spawn_preview_ready(scenario: PreviewScenario) -> PreviewHandle {
    let server = PreviewServer::bind_with_scenario("127.0.0.1:0", scenario)
        .expect("bind loopback preview");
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

fn http_patch(addr: SocketAddr, path: &str, json_body: &str) -> (String, String, String) {
    http_request(addr, "PATCH", path, Some(json_body))
}

#[derive(Clone)]
struct RecordedReq {
    method: String,
    target: String,
    status: u16,
    req_body: String,
}

struct RecordingProxy {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedReq>>>,
    stop: Arc<AtomicBool>,
    join: Option<thread::JoinHandle<()>>,
}

impl RecordingProxy {
    fn start(
        upstream: SocketAddr,
        injected_script_path: Option<&str>,
        script_body: Option<String>,
        extra_routes: Vec<(String, String, String)>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind recording proxy");
        let addr = listener.local_addr().expect("proxy addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_bg = Arc::clone(&requests);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let script_path_owned = injected_script_path.map(str::to_string);
        let script_body_owned = script_body;
        let extra = Arc::new(extra_routes);

        let join = thread::spawn(move || {
            while !stop_bg.load(Ordering::SeqCst) {
                let Ok((mut client, _)) = listener.accept() else {
                    break;
                };
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let reqs_c = Arc::clone(&reqs_bg);
                let sp = script_path_owned.clone();
                let sb = script_body_owned.clone();
                let ex = Arc::clone(&extra);
                thread::spawn(move || {
                    let _ = handle_proxy_conn(
                        &mut client,
                        upstream,
                        &reqs_c,
                        sp.as_deref(),
                        sb.as_deref(),
                        &ex,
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

    fn take_requests(&self) -> Vec<RecordedReq> {
        let mut g = self.requests.lock().unwrap();
        std::mem::take(&mut *g)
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
    requests: &Arc<Mutex<Vec<RecordedReq>>>,
    injected_script_path: Option<&str>,
    script_body: Option<&str>,
    extra_routes: &[(String, String, String)],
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

    for (route_path, content_type, content) in extra_routes {
        if target == *route_path {
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nContent-Security-Policy: {}\r\nConnection: close\r\n\r\n",
                content.len(),
                eva_web::CSP
            );
            client.write_all(resp.as_bytes())?;
            client.write_all(content.as_bytes())?;
            client.flush()?;
            return Ok(());
        }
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

    requests.lock().unwrap().push(RecordedReq {
        method,
        target: target.clone(),
        status: status_code,
        req_body: String::from_utf8_lossy(&req_body).to_string(),
    });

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

fn contains_hex_color(line: &str) -> bool {
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b != b'#' {
            continue;
        }
        // Ignore ID selectors like `#foo` by requiring CSS property context (`:` before `#`).
        if !line[..i].contains(':') {
            continue;
        }
        let tail = &line[i + 1..];
        let hex_len = tail.bytes().take_while(|c| c.is_ascii_hexdigit()).count();
        let next_boundary = tail
            .as_bytes()
            .get(hex_len)
            .map(|c| !c.is_ascii_alphanumeric() && *c != b'_' && *c != b'-')
            .unwrap_or(true);
        if matches!(hex_len, 3 | 4 | 6 | 8) && next_boundary {
            return true;
        }
    }
    false
}

fn contains_raw_px_font_size(line: &str) -> bool {
    let lower = line.to_ascii_lowercase();
    let Some((_, after)) = lower.split_once("font-size:") else {
        return false;
    };
    let val = after.split(';').next().unwrap_or("").trim();
    val.ends_with("px") && val[..val.len() - 2].trim().parse::<f32>().is_ok()
}

#[test]
fn build_assets_follow_strict_csp_tokens_and_plain_words() {
    let js_files = [
        "ui/folder-picker.js",
        "ui/view-factories.js",
        "ui/view-projects.js",
        "ui/view-settings.js",
    ];
    let css_files = ["css/factories.css", "css/projects.css"];

    for path in js_files.iter().chain(css_files.iter()) {
        let asset = eva_web::asset(path).unwrap_or_else(|| panic!("{path} must be embedded"));
        let text = std::str::from_utf8(asset.bytes).expect("embedded asset UTF-8");
        for forbidden in [
            ".style.",
            "style=",
            "cssText",
            "innerHTML",
            "outerHTML",
            "insertAdjacentHTML",
            "document.write",
        ] {
            assert!(
                !text.contains(forbidden),
                "{path} must not contain {forbidden:?}"
            );
        }
        for (idx, line) in text.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            assert!(
                !lower.contains("http://") && !lower.contains("https://"),
                "{path}:{} must not contain external URLs: {line}",
                idx + 1
            );
        }
    }

    for path in css_files {
        let text = std::str::from_utf8(eva_web::asset(path).unwrap().bytes).unwrap();
        for (idx, line) in text.lines().enumerate() {
            assert!(
                !contains_hex_color(line),
                "{path}:{} must use tokens instead of hex colors: {line}",
                idx + 1
            );
            assert!(
                !contains_raw_px_font_size(line),
                "{path}:{} must use type tokens instead of raw px font-size: {line}",
                idx + 1
            );
            assert!(
                !line.to_ascii_lowercase().contains("gradient("),
                "{path}:{} must not use CSS gradients: {line}",
                idx + 1
            );
        }
    }

    let projects_js = std::str::from_utf8(eva_web::asset("ui/view-projects.js").unwrap().bytes).unwrap();
    let projects_lower = projects_js.to_ascii_lowercase();
    for bad in ["workspace root", "cwd", "harness", "tier", "lane"] {
        assert!(
            !projects_lower.contains(bad),
            "ui/view-projects.js must not use {bad:?}"
        );
    }
    assert!(
        projects_js.contains(
            "Agents can then change files only in this project folder and cannot see your SSH keys or other projects. Off by default."
        ),
        "ui/view-projects.js must carry the exact sandbox explanation"
    );

    let settings_js = std::str::from_utf8(eva_web::asset("ui/view-settings.js").unwrap().bytes).unwrap();
    assert!(
        settings_js.contains(
            "This Eva cannot switch connections from the browser yet; use `eva freehand switch <name>`"
        ),
        "ui/view-settings.js must carry the 404 switch fallback sentence"
    );
}

#[test]
fn preview_serves_proofs_and_freehand_connection_and_callback_routes() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();

    // 1. GET /api/local/proofs returns 3 neutral proofs: verified, unproven, failed
    let (status, _, body) = http_get(addr, "/api/local/proofs");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let v: Value = serde_json::from_str(&body).expect("proofs JSON");
    let proofs = v["proofs"].as_array().expect("proofs array");
    assert_eq!(proofs.len(), 3);
    let statuses: Vec<&str> = proofs
        .iter()
        .filter_map(|p| p["status"].as_str())
        .collect();
    assert_eq!(statuses, vec!["verified", "unproven", "failed"]);
    for p in proofs {
        assert!(p["run_id"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(p["factory"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(p["candidate_sha"].as_str().is_some_and(|s| s.len() >= 8));
        assert!(p["summary"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(p["command_checks"].is_array());
        assert!(p["runtime_artifacts"].is_array());
        assert!(p["fresh_verifier"].is_object());
    }

    let (status, _, body) = http_get(addr, "/api/local/proofs?run_id=run-proof-unproven-02");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let filtered: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(filtered["proofs"].as_array().unwrap().len(), 1);
    assert_eq!(filtered["proofs"][0]["status"], "unproven");

    // 2. POST /api/local/freehand/connection validation + switch
    let (status, _, _) = http_post(addr, "/api/local/freehand/connection", r#"{"connection":""}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");
    let (status, _, _) = http_post(addr, "/api/local/freehand/connection", r#"{"connection":"unknown"}"#);
    assert_eq!(status, "HTTP/1.1 400 Bad Request");

    let (status, _, body) = http_post(
        addr,
        "/api/local/freehand/connection",
        r#"{"connection":"chatgpt"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let switched: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(switched["ok"], true);
    assert_eq!(switched["active_connection"], "chatgpt");
    assert_eq!(switched["provider"], "openai-responses");
    assert_eq!(switched["chatgpt_signed_in"], false);
    assert!(switched["message"].as_str().is_some_and(|s| !s.is_empty()));
    let conns = switched["connections"].as_array().unwrap();
    assert!(conns.iter().any(|c| c["id"] == "chatgpt" && c["active"] == true));
    assert!(conns.iter().any(|c| c["id"] == "vertex" && c["active"] == false));

    // Neither malformed nor well-formed callbacks can sign in to a preview.
    for bad in [
        "https://example.com/auth/callback?code=canary1&state=canary2",
        "http://localhost:1455/auth/callback?code=canary1&state=canary2",
        "http://127.0.0.1:1455/other?code=canary1&state=canary2",
        "http://127.0.0.1:1455/auth/callback?code=canary1",
        "http://127.0.0.1:1455/auth/callback?code=canary1&state=canary2#frag",
        "http://user@127.0.0.1:1455/auth/callback?code=canary1&state=canary2",
        "",
    ] {
        let payload = serde_json::json!({ "url": bad }).to_string();
        let (status, _, err_body) = http_post(addr, "/api/local/freehand/callback-relay", &payload);
        assert_eq!(status, "HTTP/1.1 403 Forbidden");
        assert!(
            !err_body.contains("canary1") && !err_body.contains("canary2"),
            "error must never echo query string"
        );
    }

    let (status, _, relay_body) = http_post(
        addr,
        "/api/local/freehand/callback-relay",
        r#"{"url":"http://127.0.0.1:1455/auth/callback?code=canary-secret-1&state=canary-state-2"}"#,
    );
    assert_eq!(status, "HTTP/1.1 403 Forbidden");
    assert!(
        !relay_body.contains("canary-secret-1") && !relay_body.contains("canary-state-2"),
        "relay response must never echo query string"
    );
    let relayed: Value = serde_json::from_str(&relay_body).unwrap();
    assert_eq!(relayed["ok"], false);
    assert_eq!(relayed["code"], "preview_only");

    // The sample connection can still be selected without a sign-in.
    let (status, _, body) = http_post(
        addr,
        "/api/local/freehand/connection",
        r#"{"connection":"chatgpt","model":"gpt-5.1"}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let after: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(after["chatgpt_signed_in"], false);
    assert_eq!(after["model"], "gpt-5.1");

    // 4. Per-project sandbox toggle round-trip via projects preview
    let (status, _, body) = http_patch(
        addr,
        "/api/local/projects/p_web",
        r#"{"sandbox_enabled":true}"#,
    );
    assert_eq!(status, "HTTP/1.1 200 OK");
    let patched: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(patched["project"]["sandbox_enabled"], true);

    let (status, _, body) = http_get(addr, "/api/local/projects");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let proj_list: Value = serde_json::from_str(&body).unwrap();
    assert!(proj_list["projects"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["id"] == "p_web" && p["sandbox_enabled"] == true));

    handle.stop();

    // NothingSetUp scenario serves empty proofs cleanly
    let empty_handle = spawn_preview_ready(PreviewScenario::NothingSetUp);
    let (status, _, body) = http_get(empty_handle.addr(), "/api/local/proofs");
    assert_eq!(status, "HTTP/1.1 200 OK");
    let empty_v: Value = serde_json::from_str(&body).unwrap();
    assert!(empty_v["proofs"].as_array().unwrap().is_empty());
    empty_handle.stop();
}

#[test]
fn autonomous_wizard_requires_matching_limits_trust_and_name() {
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let addr = handle.addr();
    let post = |path: &str, body: Value, status: &str| {
        let (actual, _, reply) = http_post(addr, path, &body.to_string());
        assert!(actual.contains(status), "{path} returned {actual}, {reply}");
        serde_json::from_str::<Value>(&reply).unwrap()
    };
    let level = |level| {
        post("/api/preview/work-level", serde_json::json!({"level": level}), "200");
    };
    let prepare = "/api/local/factories/prepare";
    let confirm = "/api/local/factories/confirm";
    let mut recipe = serde_json::json!({
        "folder": "/home/user/gallery", "name": "gallery", "worker": "pi",
        "checks": ["node --test"], "level": "autonomous"
    });
    level("turbo");
    post(prepare, recipe.clone(), "400");
    recipe["limits"] = serde_json::json!({"minutes_per_run":3, "runs_at_once":1, "runs_per_day":2});
    for (field, invalid) in [
        ("minutes_per_run", serde_json::json!(0)),
        ("runs_at_once", serde_json::json!(1.5)),
        ("runs_per_day", Value::Null),
    ] {
        let mut bad = recipe.clone();
        bad["limits"][field] = invalid;
        post(prepare, bad, "400");
    }
    let review = post(prepare, recipe.clone(), "200");
    assert_eq!(review["recipe"]["limits"], recipe["limits"]);
    assert_eq!(review["trust_required"], true);
    let mut payload = serde_json::json!({"confirm_id": review["confirm_id"]});
    assert_eq!(post(confirm, payload.clone(), "400")["code"], "trust_required");
    payload["trust"] = Value::Bool(true);
    assert_eq!(post(confirm, payload.clone(), "400")["code"], "autonomous_confirm_required");
    payload["confirm"] = Value::from("Gallery");
    assert_eq!(post(confirm, payload.clone(), "400")["code"], "autonomous_confirm_failed");
    let (_, _, list) = http_get(addr, "/api/local/factories");
    let data: Value = serde_json::from_str(&list).unwrap();
    assert!(data["factories"].as_array().unwrap().iter().all(|row| row["name"] != "gallery"));
    payload["confirm"] = Value::from("gallery");
    level("safe");
    post(confirm, payload.clone(), "409");
    level("turbo");
    post(confirm, payload.clone(), "404");
    payload["confirm_id"] = post(prepare, recipe.clone(), "200")["confirm_id"].clone();
    let saved = post(confirm, payload.clone(), "201");
    assert_eq!(saved["recipe"]["limits"], recipe["limits"]);
    post(confirm, payload, "404");
    handle.stop();
}

#[test]
fn autonomous_wizard_review_in_headless_browser() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let mut session = launch_cdp_session(browser);
    for (width, height, dark) in [
        (1360, 860, false), (768, 1024, true), (568, 320, false), (390, 844, true), (320, 640, false),
    ] {
        let handle = spawn_preview_ready(PreviewScenario::Default);
        let (status, _, _) = http_post(handle.addr(), "/api/preview/work-level", r#"{"level":"turbo"}"#);
        assert!(status.contains("200"));
        session
            .open_and_wait(
                &format!("http://{}/#/settings", handle.addr()),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-level-panel')",
                "Everything setting",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open Settings");
        let result = session
            .eval_promise(
                include_str!("fixtures/factory-wizard-limits.js"),
                Instant::now() + DEFAULT_STATE_WAIT_TIMEOUT,
                "Autonomous limits and typed confirmation",
            )
            .expect("evaluate wizard review");
        handle.stop();
        assert_eq!(result, serde_json::json!("ok"), "Wizard at {width}x{height}");
    }
}

#[test]
fn factory_worker_picks_only_exact_available_omp_host_presets() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let mut session = launch_cdp_session(browser);
    for (width, height, dark) in [(1360, 860, false), (390, 844, true), (320, 640, false)] {
        let handle = spawn_preview_ready(PreviewScenario::Default);
        session
            .open_and_wait(
                &format!("http://{}/#/factories", handle.addr()),
                width,
                height,
                dark,
                "!!document.querySelector('#factory-create-open')",
                "local factories",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open Build");
        let result = session
            .eval_promise(
                include_str!("fixtures/factory-wizard-omp.js"),
                Instant::now() + DEFAULT_STATE_WAIT_TIMEOUT,
                "OMP host presets in local factory setup",
            )
            .expect("evaluate worker options");
        handle.stop();
        assert_eq!(result, serde_json::json!("ok"), "OMP picker at {width}x{height}");
    }
}

#[test]
fn build_hub_preserves_maker_drafts_and_keeps_setup_local() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let mut session = launch_cdp_session(browser);
    for (width, height, dark) in [(1360, 860, false), (390, 844, true), (320, 640, false)] {
        let handle = spawn_preview_ready(PreviewScenario::Default);
        session
            .open_and_wait(
                &format!("http://{}/#/factories", handle.addr()),
                width,
                height,
                dark,
                "!!document.querySelector('#maker-skill-open')",
                "local makers",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open Build");
        let result = session
            .eval_promise(
                include_str!("fixtures/build-hub.js"),
                Instant::now() + DEFAULT_STATE_WAIT_TIMEOUT,
                "Build disclosures and separate drafts",
            )
            .expect("evaluate Build");
        handle.stop();
        assert_eq!(result, serde_json::json!("ok"), "Build at {width}x{height}");
    }
}

#[test]
fn build_factory_folder_picker_proofs_sandbox_and_freehand_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!(
            "Skipping build_factory_folder_picker_proofs_sandbox_and_freehand_in_headless_browser: no headless browser installed"
        );
        return;
    };

    let wait_helper = r##"
const issues = [];
const origConsoleError = console.error.bind(console);
console.error = (...args) => {
  issues.push("console.error: " + args.map(String).join(" "));
  origConsoleError(...args);
};
function waitForState(fn, label, maxMs = 8000) {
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
function setInputValue(el, val) {
  el.value = val;
  el.dispatchEvent(new Event("input", { bubbles: true }));
}
function checkNoOverflow(screen) {
  const diff = document.documentElement.scrollWidth - window.innerWidth;
  if (diff > 1) {
    issues.push("horizontal overflow on " + screen + ": scrollWidth=" + document.documentElement.scrollWidth + " innerWidth=" + window.innerWidth);
  }
}
"##;

    let driver_body = r##"
    // 1. Factories screen: Proof Ledger + Folder Picker + 4-step Studio
    const setup = await waitForState(
      () => document.querySelector('[data-factory-name="demo-app"] .factory-settings'),
      "demo-app setup disclosure",
    );
    if (!setup) {
      issues.push("setup disclosure missing");
    } else {
      if (setup.open) issues.push("setup should start closed");
      setup.querySelector("summary").click();
      if (!setup.open || !setup.innerText.includes("Change level")) issues.push("setup actions unreachable");
    }
    document.querySelector('#factories-tabs [data-tab="proofs"]').click();
    await waitForState(
      () => document.querySelector('#proof-ledger-list .proof-card[data-proof-status="unproven"]'),
      "Proof ledger cards rendered",
    );
    checkNoOverflow("factories");

    // Verify Verified, Unproven (amber, never green), Failed cards
    const verifiedCard = document.querySelector('.proof-card[data-proof-status="verified"]');
    const unprovenCard = document.querySelector('.proof-card[data-proof-status="unproven"]');
    const failedCard = document.querySelector('.proof-card[data-proof-status="failed"]');
    if (!verifiedCard || !unprovenCard || !failedCard) {
      issues.push("Missing one of verified/unproven/failed proof cards");
    } else {
      const uBadge = unprovenCard.querySelector('[data-proof-status-badge="unproven"]');
      const vBadge = verifiedCard.querySelector('[data-proof-status-badge="verified"]');
      if (!uBadge || uBadge.textContent.trim() !== "Unproven") {
        issues.push("Unproven status must appear as text");
      }
      if (!uBadge.classList.contains("warn") || uBadge.classList.contains("ok")) {
        issues.push("Unproven badge must use warn (amber) class, never ok (green)");
      }
      const uColor = getComputedStyle(uBadge).color;
      const vColor = getComputedStyle(vBadge).color;
      if (uColor === vColor) {
        issues.push("Unproven badge color must differ from Verified green: " + uColor);
      }
      if (!verifiedCard.textContent.includes("a1b2c3d4") || !verifiedCard.textContent.includes("cargo test --locked") || !verifiedCard.textContent.includes("browser-0.png")) {
        issues.push("Verified proof card missing SHA, command excerpt, or artifact");
      }
    }

    const filterFailed = document.querySelector('[data-proof-filter="failed"]');
    if (!filterFailed || !verifiedCard || !failedCard || !unprovenCard) {
      issues.push("proof filters missing");
    } else {
      filterFailed.click();
      if (!verifiedCard.hidden || !unprovenCard.hidden || failedCard.hidden) {
        issues.push("failed filter must only show failed records");
      }
      document.querySelector('[data-proof-filter="all"]').click();
      if (verifiedCard.hidden || verifiedCard.open) issues.push("proof starts with summary only");
      verifiedCard.querySelector("summary").click();
      if (!verifiedCard.open || !verifiedCard.innerText.includes("cargo test --locked")) {
        issues.push("expanded proof should reveal the check");
      }
    }
    document.querySelector('#factories-tabs [data-tab="factories"]').click();
    await waitForState(() => document.getElementById("factory-create-open"), "Back on Factories tab");

    // Open Create Factory wizard
    document.getElementById("factory-create-open").click();
    await waitForState(
      () => document.getElementById("factory-wizard-folder") && document.getElementById("factory-wizard-project-chips"),
      "Wizard folder input and project quick-pick chips",
    );

    // Open server folder picker dialog (starts at /home/user), navigate with ArrowDown/ArrowUp/Enter, and pick /home/user/dev/web-app
    document.getElementById("factory-wizard-browse").click();
    await waitForState(
      () => document.querySelector('#folder-picker-dialog[open] .proj-folder-item[data-path="/home/user/dev"]'),
      "Folder picker dialog loaded home folders",
    );
    const f0 = document.getElementById("fpick-folder-0");
    f0.focus();
    const listEl = document.querySelector("#folder-picker-dialog .proj-folder-list");
    listEl.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    if (document.activeElement?.id !== "fpick-folder-1") {
      issues.push("ArrowDown did not move focus to fpick-folder-1 (got " + document.activeElement?.id + ")");
    }
    listEl.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }));
    if (document.activeElement?.id !== "fpick-folder-0") {
      issues.push("ArrowUp did not move focus back to fpick-folder-0");
    }
    listEl.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }));
    listEl.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await waitForState(
      () => document.querySelector('#folder-picker-dialog .proj-folder-item[data-path="/home/user/dev/web-app"]'),
      "Navigated into /home/user/dev via Enter",
    );
    const listEl2 = document.querySelector("#folder-picker-dialog .proj-folder-list");
    const webItem = document.querySelector('#folder-picker-dialog .proj-folder-item[data-path="/home/user/dev/web-app"]');
    webItem.focus();
    listEl2.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
    await waitForState(
      () => document.querySelector('#fpick-choose[data-path="/home/user/dev/web-app"]'),
      "Navigated into /home/user/dev/web-app",
    );
    document.getElementById("fpick-choose").click();
    await waitForState(
      () => !document.getElementById("folder-picker-dialog")?.open &&
        document.getElementById("factory-wizard-folder")?.value === "/home/user/dev/web-app",
      "Folder picker filled factory-wizard-folder",
    );

    // Quick-pick registered project chip also fills the folder field
    const demoChip = document.querySelector('#factory-wizard-project-chips .factory-project-chip[data-project-folder="/home/user/demo-repo"]');
    if (!demoChip) {
      issues.push("Missing registered project quick-pick chip for demo-repo");
    } else {
      demoChip.click();
      await waitForState(
        () => document.getElementById("factory-wizard-folder")?.value === "/home/user/demo-repo",
        "Project chip filled factory-wizard-folder",
      );
    }

    // Import drawer also has Browse folders + project quick-pick chip
    document.getElementById("factory-import-open").click();
    await waitForState(
      () => document.getElementById("factory-import-browse") && document.getElementById("factory-import-project-chips"),
      "Import drawer browse button and project chips",
    );
    document.querySelector('#factory-import-project-chips .factory-project-chip[data-project-folder="/home/user/demo-repo"]').click();
    await waitForState(
      () => document.getElementById("factory-import-folder")?.value === "/home/user/demo-repo",
      "Import project chip filled factory-import-folder",
    );
    document.getElementById("factory-import-open").click();

    // Look at folder + advance through Step 2 (Purpose & checks) -> Step 3 (Proof options) -> verify loopback check + Prepare
    document.getElementById("factory-wizard-look-btn").click();
    await waitForState(() => document.getElementById("factory-look-findings"), "Look findings rendered");
    document.getElementById("factory-wizard-next-purpose").click();
    await waitForState(() => document.getElementById("factory-wizard-purpose"), "Purpose & checks step rendered");
    document.getElementById("factory-wizard-next-exec").click();
    await waitForState(() => document.getElementById("factory-wizard-proof-options"), "Proof options rendered");
    const reqArt = document.getElementById("factory-proof-require-artifacts");
    reqArt.click();
    const freshVer = document.getElementById("factory-proof-fresh-verifier");
    freshVer.click();
    setInputValue(document.getElementById("factory-proof-browser-urls"), "https" + "://example.com/nope");
    document.getElementById("factory-wizard-prepare-btn").click();
    await waitForState(
      () => document.querySelector("#factory-wizard-prepare-form .notice.danger")?.textContent.includes("loopback"),
      "Non-loopback browser URL rejected client-side",
    );
    setInputValue(document.getElementById("factory-proof-browser-urls"), "http" + "://127.0.0.1:4173/");
    setInputValue(document.getElementById("factory-proof-protected-paths"), "Cargo.lock\ntests/**");
    // A long form can leave the owner looking straight at the trust checkbox.
    // Starting the review must show the exact folder and command first.
    document.getElementById("factory-wizard-prepare-btn").scrollIntoView({ block: "end", behavior: "instant" });
    document.getElementById("factory-wizard-prepare-btn").click();
    await waitForState(
      () => document.getElementById("factory-prepare-review")?.textContent.includes("Proof checking"),
      "Prepare succeeded with proof options",
    );
    const review = document.getElementById("factory-prepare-review");
    const viewport = document.getElementById("view-host").getBoundingClientRect();
    if (review.getBoundingClientRect().top < viewport.top ||
        document.getElementById("factory-review-command").getBoundingClientRect().bottom > viewport.bottom ||
        document.getElementById("factory-wizard-trust").checked) {
      issues.push("Trust review skipped the folder or command, or preselected approval");
    }
    checkNoOverflow("factories-wizard-step2");

    // 2. Per-project Sandbox toggle round-trip in Chat project options
    window.location.hash = "#/";
    await waitForState(() => document.getElementById("chat-input"), "Chat view loaded");
    if (document.body.dataset.rail === "away") {
      document.getElementById("chat-threads-btn").click();
      await waitForState(() => document.body.dataset.rail === "over", "Phone rail drawer opened");
    }
    const projectsFold = await waitForState(
      () => document.querySelector('#one-list .hub-line[data-key="fold listProjects"]'),
      "Projects fold in #one-list",
    );
    if (projectsFold && projectsFold.getAttribute("aria-expanded") !== "true") {
      projectsFold.click();
    }
    const optsBtn = await waitForState(
      () => document.getElementById("side-acts-p_web"),
      "Project options button in #one-list",
    );
    const badgeBefore = document.querySelector('[data-project-sandbox="p_web"]');
    if (!badgeBefore || badgeBefore.dataset.sandbox !== "off" || badgeBefore.textContent.trim() !== "No sandbox") {
      issues.push("p_web initial sandbox badge should be No sandbox (off)");
    }
    optsBtn.click();
    [...document.querySelectorAll(".menu-item")].find((b) => b.textContent.trim() === "Rename or change…").click();
    await waitForState(
      () => document.querySelector('#project-dialog[open] #proj-sandbox-on') &&
        document.getElementById("proj-sandbox-backend")?.textContent.includes("bubblewrap"),
      "Project options dialog opened with sandbox toggle and bubblewrap backend",
    );
    const dlgText = document.getElementById("project-dialog").textContent || "";
    if (!dlgText.includes("Agents can then change files only in this project folder and cannot see your SSH keys or other projects. Off by default.")) {
      issues.push("Project options dialog missing exact sandbox explanation text");
    }
    document.getElementById("proj-sandbox-on").click();
    await waitForState(
      () => document.getElementById("proj-sandbox-on")?.getAttribute("aria-pressed") === "true",
      "Sandbox toggle switched to On",
    );
    document.querySelector('#project-dialog button[aria-label="Close"]').click();
    await waitForState(
      () => {
        const b = document.querySelector('[data-project-sandbox="p_web"]');
        return b && b.dataset.sandbox === "on" && b.textContent.trim() === "Sandboxed";
      },
      "Project list sandbox badge updated to Sandboxed",
    );

    // 3. FreeHand connection switcher in Settings
    document.getElementById("nav-settings").click();
    const modelsCat = await waitForState(() => document.getElementById("settings-cat-models"), "Settings categories rendered");
    modelsCat?.click();
    await waitForState(
      () => document.querySelector('#settings-freehand-connections [data-freehand-connection="chatgpt"]'),
      "FreeHand connections rendered in Settings",
    );
    checkNoOverflow("settings");
    const vertexRow = document.querySelector('[data-freehand-connection="vertex"]');
    if (!vertexRow || vertexRow.dataset.active !== "true") {
      issues.push("Vertex AI should start active");
    }
    document.getElementById("settings-fh-switch-chatgpt").click();
    await waitForState(
      () => document.querySelector('[data-freehand-connection="chatgpt"]')?.dataset.active === "true",
      "Switched active FreeHand connection to ChatGPT",
    );
    if (document.getElementById("settings-freehand-remote-chatgpt")) {
      issues.push("Remote ChatGPT sign-in helper must stay hidden on 127.0.0.1 loopback host");
    }
    checkNoOverflow("settings-after-switch");
"##;

    let result_id = "build-driver-result";
    let full_driver = format!(
        "{wait_helper}\n(async () => {{\n  try {{\n{driver_body}\n  }} catch (err) {{\n    issues.push(\"exception: \" + String(err && err.stack ? err.stack : err));\n  }}\n  const out = document.createElement(\"div\");\n  out.id = \"{result_id}\";\n  out.hidden = true;\n  out.textContent = issues.length ? \"FAIL: \" + issues.join(\" | \") : \"PASS\";\n  document.body.append(out);\n}})();\n"
    );

    let viewports: &[(&str, bool)] = &[
        ("1280,800", false),
        ("1280,800", true),
        ("375,667", false),
        ("375,667", true),
    ];

    let mut session = launch_cdp_session(browser_bin);
    let result_expr = format!(r#"document.getElementById({result_id:?})?.textContent || """#);

    for &(viewport, dark) in viewports {
        let (w, h) = parse_viewport(viewport);
        let handle = spawn_preview_ready(PreviewScenario::Default);
        let proxy = RecordingProxy::start(
            handle.addr(),
            Some("/__build_driver.js"),
            Some(full_driver.clone()),
            Vec::new(),
        );
        let url = format!("http://{}/#/factories", proxy.addr);
        let wait_res = session.open_and_wait(
            &url,
            w,
            h,
            dark,
            &result_expr,
            result_id,
            DEFAULT_STATE_WAIT_TIMEOUT,
        );
        let recorded = proxy.take_requests();
        proxy.stop();
        handle.stop();

        let result_val = wait_res
            .unwrap_or_else(|err| panic!("{result_id} failed for {viewport} dark={dark}: {err}"));
        let result = result_val.as_str().unwrap_or("");
        assert_eq!(
            result, "PASS",
            "{result_id} failed for {viewport} dark={dark}: {result}"
        );

        // Verify exact ProofConfig payload was sent on POST /api/local/factories/prepare
        let prepare_req = recorded
            .iter()
            .find(|r| r.method == "POST" && r.target == "/api/local/factories/prepare" && r.status == 200)
            .expect("POST /api/local/factories/prepare must be sent");
        let prep_json: Value = serde_json::from_str(&prepare_req.req_body).expect("prepare JSON");
        assert_eq!(prep_json["folder"], "/home/user/demo-repo");
        assert_eq!(prep_json["proof"]["enabled"], true);
        assert_eq!(prep_json["proof"]["require_artifacts"], true);
        assert_eq!(prep_json["proof"]["fresh_verifier"], true);
        assert_eq!(
            prep_json["proof"]["browser_urls"],
            serde_json::json!(["http://127.0.0.1:4173/"])
        );
        assert_eq!(
            prep_json["proof"]["protected_paths"],
            serde_json::json!(["Cargo.lock", "tests/**"])
        );

        // Verify PATCH /api/local/projects/p_web and POST /api/local/freehand/connection ran
        assert!(
            recorded.iter().any(|r| r.method == "PATCH" && r.target == "/api/local/projects/p_web" && r.status == 200),
            "PATCH /api/local/projects/p_web must succeed"
        );
        assert!(
            recorded.iter().any(|r| r.method == "POST" && r.target == "/api/local/freehand/connection" && r.status == 200),
            "POST /api/local/freehand/connection must succeed"
        );
    }
    drop(session);
}

#[test]
fn remote_chatgpt_callback_helper_and_404_fallbacks_in_headless_browser() {
    let Some(browser_bin) = find_headless_browser() else {
        eprintln!(
            "Skipping remote_chatgpt_callback_helper_and_404_fallbacks_in_headless_browser: no headless browser installed"
        );
        return;
    };

    let harness_html = r#"<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <link rel="stylesheet" href="/css/tokens.css" />
    <link rel="stylesheet" href="/css/base.css" />
    <link rel="stylesheet" href="/css/components.css" />
    <link rel="stylesheet" href="/css/factories.css" />
    <link rel="stylesheet" href="/css/projects.css" />
  </head>
  <body>
    <div id="live-announcer" class="sr-only" aria-live="polite"></div>
    <main id="mount"></main>
    <script type="module" src="/__remote_harness.js"></script>
  </body>
</html>"#
        .to_string();

    let harness_js = r##"
import { renderSettings, isLoopbackHost, validateFreehandCallbackUrl } from "/ui/view-settings.js";
import { renderFactories } from "/ui/view-factories.js";
import { relayFreehandCallback } from "/ui/api.js";

const issues = [];
const logs = [];
const origLog = console.log.bind(console);
const origErr = console.error.bind(console);
console.log = (...a) => { logs.push(a.map(String).join(" ")); origLog(...a); };
console.error = (...a) => { logs.push(a.map(String).join(" ")); origErr(...a); };

(async () => {
  try {
    if (!isLoopbackHost("127.0.0.1") || !isLoopbackHost("localhost") || !isLoopbackHost("[::1]")) {
      issues.push("isLoopbackHost failed on loopback hosts");
    }
    if (isLoopbackHost("eva.example.com") || isLoopbackHost("192.0.2.10")) {
      issues.push("isLoopbackHost falsely matched remote host");
    }

    const badCheck = validateFreehandCallbackUrl("https" + "://example.com/auth/callback?code=leakA&state=leakB");
    if (badCheck.ok || badCheck.error.includes("leakA") || badCheck.error.includes("leakB")) {
      issues.push("validateFreehandCallbackUrl failed or leaked query string");
    }

    const mount = document.getElementById("mount");
    let relayedMsg = "";
    let signedIn = false;

    const drawSettings = (extra = {}, preview = false) => {
      renderSettings(mount, {
        level: "build",
        health: { service: preview ? "eva-web-preview" : "eva-daemon", features: [] },
        harnessSettings: {
          data: {
            chat_engine: "freehand",
            available_agents: [],
            freehand: { available: true, has_acp: true, provider: "openai-responses" },
          },
          freehandConnections: [
            { id: "vertex", name: "Vertex AI", provider: "vertex", model: "gemini-2.5-pro", auth_kind: "google", active: false, ready: true, detail: "ADC ready" },
            { id: "chatgpt", name: "ChatGPT", provider: "openai-responses", model: "gpt-5", auth_kind: "chatgpt", active: true, ready: signedIn, detail: signedIn ? "Signed in" : "Sign in first" },
          ],
          freehandActiveConnection: "chatgpt",
          freehandActiveProvider: "openai-responses",
          freehandChatgptSignedIn: signedIn,
          freehandCallbackMessage: relayedMsg,
          isRemoteHost: true,
          onRelayFreehandCallback: async (url) => {
            const res = await relayFreehandCallback(url);
            relayedMsg = res.message || "";
            signedIn = Boolean(res.chatgpt_signed_in);
            drawSettings();
          },
          ...extra,
        },
      });
    };

    drawSettings({}, true);
    if (mount.querySelector("#settings-fh-callback-url, #settings-freehand-remote-chatgpt")) {
      issues.push("The preview asked for a callback");
    }

    // A non-preview host still uses its own supported relay. Stub just this
    // request in the page so the private URL never leaves the test document.
    const original = window.fetch;
    let relays = 0;
    window.fetch = async (target, options) => {
      const endpoint = new URL(target, location.href);
      if (endpoint.pathname !== "/api/local/freehand/callback-relay") return original(target, options);
      const body = JSON.parse(options.body);
      if (endpoint.origin !== location.origin || options.method !== "POST" ||
          Object.keys(body).length !== 1 || !validateFreehandCallbackUrl(body.url).ok) {
        issues.push("Wrong relay request");
      }
      relays++;
      return Response.json({ ok: true, message: "Complete", chatgpt_signed_in: true });
    };
    drawSettings();
    const helper = document.getElementById("settings-freehand-remote-chatgpt");
    if (!helper) {
      issues.push("Remote ChatGPT sign-in helper did not render for remote host");
    } else {
      const termLink = document.getElementById("settings-fh-remote-terminal-link");
      if (!termLink || termLink.getAttribute("href") !== "#/terminal?preset=freehand-login-chatgpt") {
        issues.push("Remote helper missing terminal preset link");
      }
      // Reject bad URL without echoing query string
      const input = document.getElementById("settings-fh-callback-url");
      const form = document.getElementById("settings-fh-callback-form");
      input.value = "https" + "://example.com/auth/callback?code=badSecret1&state=badState2";
      form.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
      const valMsg = document.getElementById("settings-fh-callback-validation");
      if (!valMsg || valMsg.hidden || !valMsg.textContent.trim()) {
        issues.push("Client-side validation message did not appear");
      }
      if ((mount.textContent || "").includes("badSecret1") || (mount.textContent || "").includes("badState2")) {
        issues.push("Validation echoed query string into DOM");
      }
      // Only a valid loopback callback reaches the simulated production relay.
      input.value = "http" + "://127.0.0.1:1455/auth/callback?code=goodSecret9&state=goodState8";
      form.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
      await new Promise((r) => setTimeout(r, 400));
      if (!signedIn || relays !== 1) {
        issues.push("Callback relay did not complete and set chatgpt_signed_in=true");
      }
      if ((mount.textContent || "").includes("goodSecret9") || (mount.textContent || "").includes("goodState8")) {
        issues.push("DOM leaked relayed query string");
      }
      if (logs.join("\n").includes("goodSecret9") || logs.join("\n").includes("goodState8")) {
        issues.push("Console leaked relayed query string");
      }
    }

    window.fetch = original;
    // 404 fallback on FreeHand switch
    drawSettings({ freehandSwitchUnavailable: true, freehandChatgptSignedIn: true });
    const fallbackEl = document.getElementById("settings-freehand-switch-unavailable");
    if (!fallbackEl || !fallbackEl.textContent.includes("This Eva cannot switch connections from the browser yet; use `eva freehand switch <name>`")) {
      issues.push("Missing exact 404 FreeHand switch fallback sentence");
    }

    // 404 fallback on Proof Ledger (one plain sentence, no error styling)
    renderFactories(mount, {
      uiLevel: "build",
      activeTab: "proofs",
      loading: false,
      error: "",
      data: { factories: [] },
      projects: [],
      proofsLoading: false,
      proofsUnavailable: true,
      proofsError: "",
      proofsData: null,
      wizard: { open: false, step: 1 },
      importDrawer: { open: false },
      makersUnavailable: true,
      onToggleWizard: () => {},
      onOpenWizard: () => {},
    });
    const ledger = document.getElementById("factory-proof-ledger");
    const unavail = document.getElementById("proof-ledger-unavailable");
    if (!ledger || !unavail || !unavail.textContent.trim()) {
      issues.push("Proof ledger 404 plain sentence missing");
    }
    if (ledger && ledger.querySelector(".notice.danger, .notice.warn")) {
      issues.push("Proof ledger 404 must not use error notice styling");
    }
  } catch (err) {
    issues.push("exception: " + String(err && err.stack ? err.stack : err));
  }
  const out = document.createElement("div");
  out.id = "remote-harness-result";
  out.hidden = true;
  out.textContent = issues.length ? "FAIL: " + issues.join(" | ") : "PASS";
  document.body.append(out);
})();
"##
        .to_string();

    let handle = spawn_preview_ready(PreviewScenario::Default);
    let proxy = RecordingProxy::start(
        handle.addr(),
        None,
        None,
        vec![
            (
                "/__remote_harness.html".to_string(),
                "text/html; charset=utf-8".to_string(),
                harness_html,
            ),
            (
                "/__remote_harness.js".to_string(),
                "application/javascript; charset=utf-8".to_string(),
                harness_js,
            ),
        ],
    );

    let mut session = launch_cdp_session(browser_bin);
    let url = format!("http://{}/__remote_harness.html", proxy.addr);
    let wait_res = session.open_and_wait(
        &url,
        1280,
        800,
        false,
        r#"document.getElementById("remote-harness-result")?.textContent || """#,
        "remote-harness-result",
        DEFAULT_STATE_WAIT_TIMEOUT,
    );
    let recorded = proxy.take_requests();
    proxy.stop();
    handle.stop();
    drop(session);

    let result_val = wait_res.expect("remote harness completed");
    assert_eq!(result_val.as_str().unwrap_or(""), "PASS");
    assert!(
        !recorded.iter().any(|r| r.method == "POST" && matches!(r.target.as_str(),
            "/api/local/freehand/callback-relay" | "/api/local/oauth/relay-callback")),
        "No sign-in callback should reach a preview server"
    );
}

#[test]
fn run_details_distinguish_unknown_partial_and_estimated_usage() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping run details test: no headless browser found");
        return;
    };
    let mut session = launch_cdp_session(browser);
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let url = format!("http://{}/#/runs/run-20261203-120550-6724", handle.addr());
    for (width, height, dark) in [(1280, 800, false), (320, 740, true)] {
        session
            .open_and_wait(
                &url,
                width,
                height,
                dark,
                r##"!!document.querySelector('.back-link[href="#/runs"]') && !!document.querySelector('.kv dt')"##,
                "opened run",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open fixture run");
        let result = session.eval_promise(r#"
(async () => {
  const { renderRunDetail } = await import("/ui/view-runs.js");
  const host = document.querySelector(".back-link[href='#/runs']").closest(".view").parentElement;
  const read = label => Array.from(host.querySelectorAll(".kv dt"))
    .find(dt => dt.textContent === label)?.nextElementSibling?.textContent;
  function check(cost, tokens) {
    if (read("Cost") !== cost || read("Tokens") !== tokens) {
      throw new Error("Expected " + [cost, tokens] + ", got " + [read("Cost"), read("Tokens")]);
    }
    const panel = Array.from(host.querySelectorAll(".kv")).find(kv => kv.textContent.includes("Tokens"));
    if (!panel?.parentElement.textContent.includes("provider")) throw new Error("missing billing context");
    if (panel.scrollWidth > panel.clientWidth + 1) throw new Error("usage overflow");
  }
  check("$0.34 (estimate)", (21857).toLocaleString());
  for (const [amount, counts, cost, tokens] of [
    [0, { prompt: 0, completion: 0 }, "Unavailable", "Unavailable"],
    [null, null, "Unavailable", "Unavailable"],
    [0, { prompt: 10, completion: 5 }, "Unavailable", "15"],
    [0.0003, { prompt: 21, completion: 0 }, "Under $0.01 (estimate)", "21 input · output unavailable"],
    [0.0099, { completion: 12 }, "Under $0.01 (estimate)", "12 output · input unavailable"],
    [0.01, undefined, "$0.01 (estimate)", "Unavailable"],
    [-1, { prompt: -1, completion: 0.5 }, "Unavailable", "Unavailable"],
    [Infinity, { prompt: Number.MAX_SAFE_INTEGER, completion: 1 }, "Unavailable", "Unavailable"],
  ]) {
    const run = { id: "demo", title: "Check usage", state: "done", cost_usd: amount, tokens: counts };
    renderRunDetail(host, { run });
    check(cost, tokens);
  }
  return "ok";
})()
"#, Instant::now() + DEFAULT_STATE_WAIT_TIMEOUT, "run usage cases").expect("evaluate usage");
        assert_eq!(result, "ok");
    }
    handle.stop();
}

#[test]
fn queued_and_paused_run_activity_never_implies_execution_or_an_approval() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping run state test: no headless browser found");
        return;
    };
    let mut session = launch_cdp_session(browser);
    let handle = spawn_preview_ready(PreviewScenario::Default);
    let url = format!("http://{}/#/runs/run-20261203-120550-6724", handle.addr());
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 740, false)] {
        session
            .open_and_wait(
                &url,
                width,
                height,
                dark,
                r##"!!document.querySelector('.back-link[href="#/runs"]') && !!document.querySelector('.kv dt')"##,
                "opened run",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open fixture run");
        let result = session.eval_promise(r##"
(async () => {
  const { renderRunDetail, renderRunsList } = await import("/ui/view-runs.js");
  const { projectRows } = await import("/ui/watch-sources.js");
  const { needsAttention, runMarkState } = await import("/ui/dom.js");
  const host = document.querySelector(".back-link[href='#/runs']").closest(".view").parentElement;
  const project = { id: "p", name: "test", folder: "/project" };
  const blank = { text: "Unsaved reply", busy: false, confirming: true };
  const stale = { title: "Short task", repo: "/project", progress_pct: 75,
    live: { line: "Old live step", stalled: true }, stage: { id: "build", title: "Building" },
    plan: { text: "Earlier plan" }, questions: [{id:"before", prompt:"Historical question"}],
    needs: { kind: "input", summary: "Old input request" },
    timeline: [{ id: "build", title: "Building", state: "running" }, { id: "plan", title: "Plan", state: "waiting" }] };
  const queue = { ...stale, id: "queue", state: "running", status: "queued", state_label: "Running" };
  const pause = { ...stale, id: "pause", state: "waiting", status: "paused", state_label: "Waiting for you" };
  const check = (v, label) => { if (!v) throw new Error(label); };
  const controls = "#run-reply-panel, #run-reply-jump, #run-questions-panel";
  for (const [run,label] of [[queue,"Queued"],[pause,"Paused"]]) {
    renderRunDetail(host, { run, reply: blank });
    check(host.querySelector(".detail-chips")?.textContent.includes(label), "missing " + label);
    check(!host.querySelector(controls), "stale owner action for " + label);
    check(!/Old live step|In progress|Waiting for you|Old input request|Earlier plan|Historical question|75%|Stage: Building/.test(host.innerText),
      "stale progress for " + label);
    check(host.scrollWidth <= host.clientWidth + 1, "overflow on " + label);
  }
  check(!needsAttention(queue) && runMarkState(queue) === "idle" && needsAttention(pause), "wrong attention level");
  const runs = [pause, queue];
  renderRunsList(host, { data: { runs } });
  check(host.innerText.includes("Queued") && host.innerText.includes("Paused") &&
        !/Old live step|Old input request/.test(host.innerText), "list labels");
  const rows = projectRows(project, [project], {}, { runs }, {}, {});
  check(rows.length === 2 && rows.some(r => r.state === "queued" && r.stage === "Queued") &&
        rows.some(r => r.state === "paused" && r.stage === "Paused"), "Watch treated a wait as live work");
  const plan = { ...pause, status: "awaiting_approval", stage: { id: "spec_review", title: "Plan" },
                 needs: { kind: "approval", summary: "Please review" } };
  const guard = { ...plan, stage: { id: "guardrails", title: "Review" } };
  renderRunDetail(host, { run: guard, reply: blank });
  check(!host.querySelector(controls) && host.innerText.includes("approval"), "guard review was a reply");
  renderRunDetail(host, { run: { ...plan, stage: null, needs: { kind: "approval", separate_review: true } }, reply: blank });
  check(!host.querySelector(controls) && host.innerText.includes("wb inbox"), "missing stage hid separate review");
  renderRunDetail(host, { run: plan, reply: { ...blank, confirming: false } });
  check(host.querySelector("#run-reply-text")?.value === blank.text && host.querySelector("#run-plan-panel"), "plan reply unavailable");
  for (const other of [{ ...plan, machine: "remote" }, { ...plan, status: "blocked" },
                       { ...plan, state: "done" }]) {
    renderRunDetail(host, { run: other, reply: blank });
    check(!host.querySelector(controls), "unexpected reply action");
  }
  return "ok";
})()
"##, Instant::now() + DEFAULT_STATE_WAIT_TIMEOUT, "run states").expect("evaluate run states");
        assert_eq!(result, "ok");
    }
    handle.stop();
}
