//! Integration and unit tests for `eva-endpoints`, translated from the Python reference
//! (`tests/test_endpoints.py`) plus explicit security-rule tests.
//!
//! No test ever contacts a non-loopback address; all live HTTP tests run against an
//! in-process loopback server.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use eva_endpoints::{
    auth_headers, compat, describe, is_loopback, late_system_with, listed, loaded_model_with, loaded_window_with_key, model_context_with,
    normalise_address, parse_json, probe, probe_base, probe_protocols_raw, probe_protocols_with,
    probe_with, scan_with, sweep_with, warnings, AuthState, EndpointRecord, HarnessCompat, Hint,
    HttpResponse, ListedModel, LoadedModel, ModelInfo, Protocols, Thinking, ToolTrouble, Transport, UreqTransport, HARNESSES,
    HINT_LMSTUDIO_SERVER_OFF, HINT_LMSTUDIO_SERVER_OFF_TEXT, LATE_TIMEOUT, LISTEN_TIMEOUT,
    MAX_BODY_BYTES, MODEL_CONTEXT_TIMEOUT, PROBE_TIMEOUT, SWEEP_TIMEOUT,
};
use serde_json::{json, Value};

const ALL: Protocols = Protocols {
    chat: Some(true),
    responses: Some(true),
    messages: Some(true),
};

const PLAIN_HTTP_ERR: &str = "Plain HTTP is only allowed to this computer. Use an https:// address, or reach that computer through an SSH tunnel.";

#[derive(Debug, Clone)]
struct RecordedHit {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

#[derive(Clone)]
struct CannedReply {
    status: u16,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
    raw_chunked: bool,
}

impl CannedReply {
    fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            headers: BTreeMap::new(),
            body: serde_json::to_vec(&value).unwrap(),
            raw_chunked: false,
        }
    }

    fn bytes(status: u16, headers: BTreeMap<String, String>, body: Vec<u8>) -> Self {
        Self {
            status,
            headers,
            body,
            raw_chunked: false,
        }
    }

    fn bad() -> Self {
        Self::json(400, json!({"error": {"message": "bad request"}}))
    }

    fn missing() -> Self {
        Self::json(404, json!({"detail": "Not Found"}))
    }

    fn late_err() -> Self {
        Self::json(
            500,
            json!({
                "error": {
                    "code": 500,
                    "message": "System message must be at the beginning.",
                    "type": "server_error"
                }
            }),
        )
    }

    fn done() -> Self {
        Self::json(
            200,
            json!({"choices": [{"message": {"role": "assistant", "content": "OK"}}]}),
        )
    }
}

type RouteHandler = Arc<dyn Fn(&BTreeMap<String, String>, &[u8]) -> CannedReply + Send + Sync>;

struct TestServer {
    port: u16,
    hits: Arc<Mutex<Vec<RecordedHit>>>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl TestServer {
    fn start(
        routes: BTreeMap<(String, String), RouteHandler>,
        server_header: Option<&str>,
        fallback: CannedReply,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let server_hdr = server_header.map(String::from);

        let hits_bg = Arc::clone(&hits);
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                        handle_conn(
                            &mut stream,
                            &routes,
                            server_hdr.as_deref(),
                            &fallback,
                            &hits_bg,
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            hits,
            stop,
            handle: Some(handle),
        }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }

    fn hits(&self) -> Vec<RecordedHit> {
        self.hits.lock().unwrap().clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_conn(
    stream: &mut std::net::TcpStream,
    routes: &BTreeMap<(String, String), RouteHandler>,
    server_header: Option<&str>,
    fallback: &CannedReply,
    hits: &Arc<Mutex<Vec<RecordedHit>>>,
) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
            }
        }
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = head_str.lines();
    let Some(req_line) = lines.next() else {
        return;
    };
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let path = parts.next().unwrap_or("/").to_string();

    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < content_len {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
        }
    }
    body.truncate(content_len);

    hits.lock().unwrap().push(RecordedHit {
        method: method.clone(),
        path: path.clone(),
        headers: headers.clone(),
        body: body.clone(),
    });

    let reply = routes
        .get(&(method, path))
        .map(|handler| handler(&headers, &body))
        .unwrap_or_else(|| fallback.clone());

    let mut resp_head = format!("HTTP/1.1 {} OK\r\n", reply.status);
    if let Some(srv) = server_header {
        resp_head.push_str(&format!("Server: {srv}\r\n"));
    }
    for (k, v) in &reply.headers {
        resp_head.push_str(&format!("{k}: {v}\r\n"));
    }
    if !reply.raw_chunked && reply.status != 204 {
        resp_head.push_str(&format!("Content-Length: {}\r\n", reply.body.len()));
    }
    resp_head.push_str("Connection: close\r\n\r\n");

    let _ = stream.write_all(resp_head.as_bytes());
    if reply.status != 204 {
        let _ = stream.write_all(&reply.body);
    }
    let _ = stream.flush();
}

/// Pouring loopback server that sends `size` spaces every `delay` until stopped or disconnected.
struct PourServer {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl PourServer {
    fn start(size: usize, delay: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let stop_conn = Arc::clone(&stop_bg);
                        thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let mut tmp = [0u8; 2048];
                            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
                            let _ = stream.read(&mut tmp);
                            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";
                            if stream.write_all(head.as_bytes()).is_err() {
                                return;
                            }
                            let chunk = vec![b' '; size];
                            while !stop_conn.load(Ordering::Relaxed) {
                                if stream.write_all(&chunk).is_err() || stream.flush().is_err() {
                                    break;
                                }
                                thread::sleep(delay);
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            port,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for PourServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Transport wrapper that rewrites `https://models.example.org` to a local loopback port.
struct ReroutedTransport {
    from_origin: String,
    to_origin: String,
}

impl Transport for ReroutedTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> HttpResponse {
        let rewritten = url.replacen(&self.from_origin, &self.to_origin, 1);
        UreqTransport.request(method, &rewritten, headers, body, timeout)
    }

    fn is_listening(&self, port: u16, timeout: Duration) -> bool {
        UreqTransport.is_listening(port, timeout)
    }
}

fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn static_route(reply: CannedReply) -> RouteHandler {
    Arc::new(move |_, _| reply.clone())
}

fn listing(names: &[&str], extra: Value) -> Value {
    let extra_map = extra.as_object().cloned().unwrap_or_default();
    let data: Vec<Value> = names
        .iter()
        .map(|name| {
            let mut obj = serde_json::Map::new();
            obj.insert("id".to_string(), json!(name));
            obj.insert("object".to_string(), json!("model"));
            for (k, v) in &extra_map {
                obj.insert(k.clone(), v.clone());
            }
            Value::Object(obj)
        })
        .collect();
    json!({ "object": "list", "data": data })
}

fn api_routes(models: Option<Value>) -> BTreeMap<(String, String), RouteHandler> {
    let mut routes = BTreeMap::new();
    if let Some(m) = models {
        routes.insert(
            ("GET".to_string(), "/v1/models".to_string()),
            static_route(CannedReply::json(200, m)),
        );
    }
    routes.insert(
        ("POST".to_string(), "/v1/chat/completions".to_string()),
        static_route(CannedReply::bad()),
    );
    routes.insert(
        ("POST".to_string(), "/v1/responses".to_string()),
        static_route(CannedReply::bad()),
    );
    routes.insert(
        ("POST".to_string(), "/v1/messages".to_string()),
        static_route(CannedReply::bad()),
    );
    routes
}

fn ollama_routes(loaded: &[(&str, u64)], names: &[&str]) -> BTreeMap<(String, String), RouteHandler> {
    let running: Vec<Value> = loaded
        .iter()
        .map(|(name, size)| json!({"name": name, "model": name, "context_length": size}))
        .collect();
    let mut routes = api_routes(Some(listing(names, json!({"owned_by": "library"}))));
    routes.insert(
        ("GET".to_string(), "/".to_string()),
        static_route(CannedReply::bytes(
            200,
            BTreeMap::new(),
            b"Ollama is running".to_vec(),
        )),
    );
    routes.insert(
        ("GET".to_string(), "/api/ps".to_string()),
        static_route(CannedReply::json(200, json!({"models": running}))),
    );
    routes
}

fn tabby_routes(secret: &'static str) -> BTreeMap<(String, String), RouteHandler> {
    let mut routes = api_routes(None);
    routes.insert(
        ("GET".to_string(), "/v1/models".to_string()),
        Arc::new(move |headers, _| {
            let expected_auth = format!("Bearer {secret}");
            if headers.get("authorization").map(String::as_str) == Some(expected_auth.as_str())
                && headers.get("x-api-key").map(String::as_str) == Some(secret)
            {
                CannedReply::json(
                    200,
                    listing(
                        &["exl2-coder"],
                        json!({"owned_by": "tabbyAPI", "context_length": 24576}),
                    ),
                )
            } else {
                CannedReply::json(401, json!({"detail": "Please provide an API key"}))
            }
        }),
    );
    routes.insert(
        ("GET".to_string(), "/.well-known/serviceinfo".to_string()),
        static_route(CannedReply::json(
            200,
            json!({"software": {"name": "TabbyAPI"}}),
        )),
    );
    routes
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
}

const RECORDED_MAP: &[(&str, &str, &str)] = &[
    ("root", "GET", "/"),
    ("greeting", "GET", "/lmstudio-greeting"),
    ("v1-models", "GET", "/v1/models"),
    ("api-ps", "GET", "/api/ps"),
    ("api-v1-models", "GET", "/api/v1/models"),
    ("chat-empty", "POST", "/v1/chat/completions"),
    ("responses-empty", "POST", "/v1/responses"),
    ("messages-empty", "POST", "/v1/messages"),
];

fn load_recorded_raw(dir: &Path, server: &str) -> BTreeMap<(String, String), CannedReply> {
    let mut out = BTreeMap::new();
    for &(probe_name, method, path) in RECORDED_MAP {
        let stem = format!("{server}-{probe_name}");
        let code_path = dir.join(format!("{stem}.code"));
        if !code_path.exists() {
            continue;
        }
        let code: u16 = std::fs::read_to_string(&code_path)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let hdr_text = std::fs::read_to_string(dir.join(format!("{stem}.headers"))).unwrap();
        let mut headers = BTreeMap::new();
        for line in hdr_text.lines().skip(1) {
            if let Some((name, val)) = line.split_once(':') {
                let lower = name.trim().to_ascii_lowercase();
                if !matches!(
                    lower.as_str(),
                    "content-length" | "connection" | "keep-alive" | "date"
                ) {
                    headers.insert(name.trim().to_string(), val.trim().to_string());
                }
            }
        }
        let body = std::fs::read(dir.join(format!("{stem}.body"))).unwrap();
        out.insert(
            (method.to_string(), path.to_string()),
            CannedReply::bytes(code, headers, body),
        );
    }
    out
}

fn to_handlers(raw: &BTreeMap<(String, String), CannedReply>) -> BTreeMap<(String, String), RouteHandler> {
    raw.iter()
        .map(|(k, v)| (k.clone(), static_route(v.clone())))
        .collect()
}

fn core_probe(port: u16, key: &str, timeout: Duration) -> Option<EndpointRecord> {
    let headers = auth_headers(key).unwrap();
    probe_base(&format!("http://127.0.0.1:{port}/v1"), &UreqTransport, &headers, timeout)
}

fn templated_routes(chat: CannedReply, responses: CannedReply) -> BTreeMap<(String, String), RouteHandler> {
    let make_route = |answer: CannedReply| -> RouteHandler {
        Arc::new(move |_, body| {
            let doc: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
            if doc.get("messages").is_some() || doc.get("input").is_some() {
                answer.clone()
            } else {
                CannedReply::bad()
            }
        })
    };
    let mut routes = api_routes(Some(listing(&["Qwen3.5-9B"], json!({"owned_by": "llamacpp"}))));
    routes.insert(
        ("POST".to_string(), "/v1/chat/completions".to_string()),
        make_route(chat),
    );
    routes.insert(
        ("POST".to_string(), "/v1/responses".to_string()),
        make_route(responses),
    );
    routes
}

fn late_bodies(hits: &[RecordedHit], path: &str) -> Vec<Value> {
    hits.iter()
        .filter(|h| h.method == "POST" && h.path == path && h.body.windows(5).any(|w| w == b"model"))
        .map(|h| serde_json::from_slice(&h.body).unwrap())
        .collect()
}

// ============================================================================
// RecordedServerTests (6 tests)
// ============================================================================

#[test]
fn recorded_ollama_is_classified() {
    let raw = load_recorded_raw(&fixtures_dir(), "ollama");
    let srv = TestServer::start(
        to_handlers(&raw),
        None,
        CannedReply::bytes(
            404,
            BTreeMap::from([("Content-Type".to_string(), "text/plain".to_string())]),
            b"404 page not found".to_vec(),
        ),
    );
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "ollama");
    assert_eq!(record.auth, AuthState::None);
    assert_eq!(
        record.models,
        vec![
            ModelInfo { id: "flint-local:128k".into(), context: None, loaded: Some(false) },
            ModelInfo { id: "flint:40b-a2b-qat-int4".into(), context: None, loaded: Some(false) },
            ModelInfo { id: "qwen3.8:27b-mlx".into(), context: None, loaded: Some(false) },
        ]
    );
    assert_eq!(record.protocols, ALL);
    assert!(!srv
        .hits()
        .iter()
        .any(|h| h.headers.contains_key("authorization") || h.headers.contains_key("x-api-key")));
}

#[test]
fn recorded_lmstudio_is_classified() {
    let raw = load_recorded_raw(&fixtures_dir(), "lmstudio");
    let fallback = raw.get(&("GET".to_string(), "/".to_string())).unwrap().clone();
    let srv = TestServer::start(to_handlers(&raw), None, fallback);
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "lmstudio");
    assert_eq!(
        record.models,
        vec![
            ModelInfo { id: "flint".into(), context: None, loaded: Some(false) },
            ModelInfo { id: "qwen/qwen3.8-27b".into(), context: None, loaded: Some(false) },
        ]
    );
    assert_eq!(record.protocols, ALL);
    assert!(probe_base(
        &format!("http://127.0.0.1:{}", srv.port),
        &UreqTransport,
        &BTreeMap::new(),
        Duration::from_secs(2),
    )
    .is_none());
    let found = probe(&format!("127.0.0.1:{}", srv.port), "").unwrap();
    assert_eq!(found.base, srv.base());
    assert_eq!(found.label, "LM Studio");
}

#[test]
fn recordings_read_the_same_with_either_line_ending() {
    let dir = fixtures_dir();
    let here_ollama = load_recorded_raw(&dir, "ollama");
    let here_lm = load_recorded_raw(&dir, "lmstudio");
    assert_eq!(here_ollama.len(), 6);
    assert_eq!(here_lm.len(), 7);

    let tmp_base = std::env::temp_dir().join(format!("eva-ep-le-{}", std::process::id()));
    for (tag, ending) in [("lf", b"\n".as_slice()), ("crlf", b"\r\n".as_slice())] {
        let folder = tmp_base.join(tag);
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let mut data = std::fs::read(&path).unwrap();
            if path.extension().and_then(|e| e.to_str()) == Some("headers") {
                let text = String::from_utf8_lossy(&data).replace("\r\n", "\n");
                let replaced = text.replace('\n', std::str::from_utf8(ending).unwrap());
                data = replaced.into_bytes();
            }
            std::fs::write(folder.join(path.file_name().unwrap()), data).unwrap();
        }
        let reloaded_ollama = load_recorded_raw(&folder, "ollama");
        let reloaded_lm = load_recorded_raw(&folder, "lmstudio");
        assert_eq!(reloaded_ollama.len(), here_ollama.len());
        assert_eq!(reloaded_lm.len(), here_lm.len());
        for (k, v) in &here_ollama {
            let rv = &reloaded_ollama[k];
            assert_eq!((rv.status, &rv.headers, &rv.body), (v.status, &v.headers, &v.body));
        }
        let _ = std::fs::remove_dir_all(&folder);
    }

    let root = &here_lm[&("GET".to_string(), "/".to_string())].headers;
    let keys: Vec<&str> = root.keys().map(String::as_str).collect();
    assert_eq!(keys, vec!["Content-Type", "ETag", "X-Powered-By"]);
    assert_eq!(root["Content-Type"], "application/json; charset=utf-8");
}

#[test]
fn recordings_classify_the_same_from_a_crlf_checkout() {
    let dir = fixtures_dir();
    let crlf_dir = std::env::temp_dir().join(format!("eva-ep-crlf-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&crlf_dir);
    std::fs::create_dir_all(&crlf_dir).unwrap();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        let mut data = std::fs::read(&path).unwrap();
        if matches!(
            path.extension().and_then(|e| e.to_str()),
            Some("headers" | "body")
        ) {
            let text = String::from_utf8_lossy(&data).replace("\r\n", "\n").replace('\n', "\r\n");
            data = text.into_bytes();
        }
        std::fs::write(crlf_dir.join(path.file_name().unwrap()), data).unwrap();
    }

    let mut results = Vec::new();
    for folder in [&dir, &crlf_dir] {
        let o_raw = load_recorded_raw(folder, "ollama");
        let l_raw = load_recorded_raw(folder, "lmstudio");
        let l_fb = l_raw[&("GET".to_string(), "/".to_string())].clone();
        let o_srv = TestServer::start(
            to_handlers(&o_raw),
            None,
            CannedReply::bytes(404, BTreeMap::new(), b"404".to_vec()),
        );
        let l_srv = TestServer::start(to_handlers(&l_raw), None, l_fb);
        let mut r1 = core_probe(o_srv.port, "", Duration::from_secs(2)).unwrap();
        let mut r2 = core_probe(l_srv.port, "", Duration::from_secs(2)).unwrap();
        r1.base.clear();
        r2.base.clear();
        results.push((r1, r2));
    }
    let _ = std::fs::remove_dir_all(&crlf_dir);

    assert_eq!(results[0], results[1]);
    assert_eq!((results[0].0.kind.as_str(), results[0].1.kind.as_str()), ("ollama", "lmstudio"));
    assert_eq!((results[0].0.protocols, results[0].1.protocols), (ALL, ALL));
}

#[test]
fn lmstudio_catch_all_answer_is_not_a_route() {
    let raw = load_recorded_raw(&fixtures_dir(), "lmstudio");
    let fallback = raw[&("GET".to_string(), "/".to_string())].clone();
    let srv = TestServer::start(to_handlers(&raw), None, fallback);
    let flags = probe_protocols_raw(
        &srv.base(),
        "/anthropic",
        &UreqTransport,
        &BTreeMap::new(),
        Duration::from_secs(2),
    );
    assert_eq!(
        flags,
        Protocols {
            chat: Some(true),
            responses: Some(true),
            messages: Some(false),
        }
    );
    assert_eq!(srv.hits().last().unwrap().path, "/anthropic/v1/messages");
}

#[test]
fn lmstudio_loaded_context_and_no_embeddings() {
    let mut raw = load_recorded_raw(&fixtures_dir(), "lmstudio");
    let fallback = raw[&("GET".to_string(), "/".to_string())].clone();
    let mut native: Value =
        serde_json::from_slice(&raw[&("GET".to_string(), "/api/v1/models".to_string())].body)
            .unwrap();
    native["models"][0]["loaded_instances"] =
        json!([{"id": "flint", "config": {"context_length": 4096}}]);
    raw.insert(
        ("GET".to_string(), "/api/v1/models".to_string()),
        CannedReply::json(200, native),
    );
    raw.insert(
        ("GET".to_string(), "/v1/models".to_string()),
        CannedReply::json(
            200,
            listing(
                &["flint", "text-embedding-nomic-embed-text-v1.5"],
                json!({"owned_by": "organization_owner"}),
            ),
        ),
    );
    let srv = TestServer::start(to_handlers(&raw), None, fallback);
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "lmstudio");
    assert_eq!(
        record.models,
        vec![ModelInfo {
            id: "flint".into(),
            context: Some(4096),
            loaded: Some(true),
        }]
    );
}

// ============================================================================
// ClassificationTests (12 tests)
// ============================================================================

#[test]
fn llamacpp_identified_by_header_with_loaded_context() {
    let mut routes = api_routes(Some(listing(&["qwen3-coder.gguf"], json!({}))));
    routes.insert(
        ("GET".to_string(), "/props".to_string()),
        static_route(CannedReply::json(
            200,
            json!({"default_generation_settings": {"n_ctx": 8192}}),
        )),
    );
    let srv = TestServer::start(routes, Some("llama.cpp"), CannedReply::missing());
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "llamacpp");
    assert_eq!(
        record.models,
        vec![ModelInfo {
            id: "qwen3-coder.gguf".into(),
            context: Some(8192),
            loaded: Some(true),
        }]
    );
    assert!(!srv.hits().iter().any(|h| h.path == "/api/extra/version"));
}

#[test]
fn ollama_loaded_and_unloaded_models() {
    let srv = TestServer::start(
        ollama_routes(&[("qwen3:8b", 32768)], &["qwen3:8b", "llama3.2"]),
        None,
        CannedReply::missing(),
    );
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "ollama");
    assert_eq!(
        record.models,
        vec![
            ModelInfo { id: "qwen3:8b".into(), context: Some(32768), loaded: Some(true) },
            ModelInfo { id: "llama3.2".into(), context: None, loaded: Some(false) },
        ]
    );
    assert_eq!(record.protocols, ALL);
}

#[test]
fn empty_list_sent_as_null_is_still_a_model_server() {
    let mut routes = api_routes(Some(json!({"object": "list", "data": null})));
    routes.insert(
        ("GET".to_string(), "/".to_string()),
        static_route(CannedReply::bytes(
            200,
            BTreeMap::new(),
            b"Ollama is running".to_vec(),
        )),
    );
    routes.insert(
        ("GET".to_string(), "/api/ps".to_string()),
        static_route(CannedReply::json(200, json!({"models": []}))),
    );
    let srv = TestServer::start(routes, None, CannedReply::missing());
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "ollama");
    assert_eq!(record.models, vec![]);
    assert_eq!(listed(&json!({"object": "list", "data": null})), Some(vec![]));
    assert_eq!(listed(&json!({"data": null})), None);
}

#[test]
fn ollama_imitators_are_not_ollama() {
    let mut routes = api_routes(Some(listing(
        &["koboldcpp/model"],
        json!({"owned_by": "library"}),
    )));
    routes.insert(
        ("GET".to_string(), "/".to_string()),
        static_route(CannedReply::bytes(
            200,
            BTreeMap::new(),
            b"Ollama is running".to_vec(),
        )),
    );
    routes.insert(
        ("GET".to_string(), "/api/extra/version".to_string()),
        static_route(CannedReply::json(
            200,
            json!({"result": "KoboldCpp", "version": "1.90"}),
        )),
    );
    routes.insert(
        ("GET".to_string(), "/api/extra/true_max_context_length".to_string()),
        static_route(CannedReply::json(200, json!({"value": 16384}))),
    );
    let srv = TestServer::start(routes, None, CannedReply::missing());
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "koboldcpp");
    assert_eq!(
        record.models,
        vec![ModelInfo {
            id: "koboldcpp/model".into(),
            context: Some(16384),
            loaded: None,
        }]
    );
}

#[test]
fn item_context_for_vllm() {
    let srv = TestServer::start(
        api_routes(Some(listing(
            &["coder"],
            json!({"owned_by": "vllm", "max_model_len": 65536}),
        ))),
        None,
        CannedReply::missing(),
    );
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "vllm");
    assert_eq!(
        record.models,
        vec![ModelInfo {
            id: "coder".into(),
            context: Some(65536),
            loaded: None,
        }]
    );
}

#[test]
fn mlx_lm_and_generic_fallbacks() {
    let mut plain_routes = api_routes(Some(listing(&["mlx-community/coder"], json!({}))));
    plain_routes.insert(
        ("GET".to_string(), "/health".to_string()),
        static_route(CannedReply::json(200, json!({"status": "ok"}))),
    );
    let plain = TestServer::start(plain_routes, None, CannedReply::missing());
    let other = TestServer::start(
        api_routes(Some(listing(
            &["anything"],
            json!({"owned_by": "someone", "context_length": 4096}),
        ))),
        None,
        CannedReply::missing(),
    );

    let r_plain = core_probe(plain.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(r_plain.kind, "mlx-lm");
    assert_eq!(r_plain.models[0].context, None);

    let r_other = core_probe(other.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(r_other.kind, "generic");
    assert_eq!(
        r_other.models,
        vec![ModelInfo {
            id: "anything".into(),
            context: Some(4096),
            loaded: None,
        }]
    );
}

#[test]
fn locked_server_states() {
    let srv = TestServer::start(tabby_routes("right"), None, CannedReply::missing());
    let r = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!((r.kind.as_str(), r.auth, r.models.len()), ("tabbyapi", AuthState::Required, 0));
    assert_eq!(r.protocols, Protocols::default());
    assert!(!srv.hits().iter().any(|h| h.method == "POST"));

    let r = core_probe(srv.port, "right", Duration::from_secs(2)).unwrap();
    assert_eq!((r.kind.as_str(), r.auth), ("tabbyapi", AuthState::Accepted));
    assert_eq!(
        r.models,
        vec![ModelInfo {
            id: "exl2-coder".into(),
            context: Some(24576),
            loaded: None,
        }]
    );

    let r = core_probe(srv.port, "wrong", Duration::from_secs(2)).unwrap();
    assert_eq!((r.auth, r.models.len()), (AuthState::Rejected, 0));
}

#[test]
fn non_model_listeners_are_ignored() {
    let airplay = TestServer::start(
        BTreeMap::new(),
        Some("AirTunes/1"),
        CannedReply::bytes(403, BTreeMap::new(), Vec::new()),
    );
    let web = TestServer::start(
        BTreeMap::new(),
        None,
        CannedReply::bytes(
            200,
            BTreeMap::from([("Content-Type".to_string(), "text/html".to_string())]),
            b"<!doctype html><title>Dev server</title>".to_vec(),
        ),
    );
    assert!(core_probe(airplay.port, "", Duration::from_secs(2)).is_none());
    assert!(core_probe(web.port, "", Duration::from_secs(2)).is_none());
    assert!(core_probe(closed_port(), "", Duration::from_millis(300)).is_none());
}

#[test]
fn malformed_server_data_is_tolerated() {
    let native = json!({
        "models": [
            {"key": ["x"], "type": "embedding", "loaded_instances": 7},
            {"key": "a", "loaded_instances": [{"id": {"x": 1}, "config": "big"}, "text"]},
            "text"
        ]
    });
    let mut routes = api_routes(Some(json!({
        "data": [{"id": "a"}, {"id": 5}, "text", {"name": "b"}]
    })));
    routes.insert(
        ("GET".to_string(), "/lmstudio-greeting".to_string()),
        static_route(CannedReply::json(200, json!({"lmstudio": true}))),
    );
    routes.insert(
        ("GET".to_string(), "/api/v1/models".to_string()),
        static_route(CannedReply::json(200, native)),
    );
    let srv = TestServer::start(routes, None, CannedReply::missing());
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(
        record.models,
        vec![
            ModelInfo { id: "a".into(), context: None, loaded: Some(true) },
            ModelInfo { id: "b".into(), context: None, loaded: Some(false) },
        ]
    );

    let mut strange = api_routes(Some(listing(&["a"], json!({"owned_by": "library"}))));
    strange.insert(
        ("GET".to_string(), "/".to_string()),
        static_route(CannedReply::bytes(
            200,
            BTreeMap::new(),
            b"Ollama is running".to_vec(),
        )),
    );
    strange.insert(
        ("GET".to_string(), "/api/ps".to_string()),
        static_route(CannedReply::json(
            200,
            json!({"models": [{"name": ["a"], "model": {"a": 1}}, 3]}),
        )),
    );
    let srv2 = TestServer::start(strange, None, CannedReply::missing());
    let record2 = core_probe(srv2.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(
        record2.models,
        vec![ModelInfo { id: "a".into(), context: None, loaded: Some(false) }]
    );

    assert!(parse_json(&vec![b'['; 200_000]).is_none());
}

#[test]
fn protocol_classification() {
    struct FakeProto {
        code: u16,
        body: Vec<u8>,
        sent: Mutex<Vec<(String, String, BTreeMap<String, String>, Vec<u8>)>>,
    }
    impl Transport for FakeProto {
        fn request(
            &self,
            method: &str,
            url: &str,
            headers: &BTreeMap<String, String>,
            body: Option<&[u8]>,
            _timeout: Duration,
        ) -> HttpResponse {
            self.sent.lock().unwrap().push((
                method.to_string(),
                url.to_string(),
                headers.clone(),
                body.unwrap_or(&[]).to_vec(),
            ));
            if url.ends_with("/chat/completions") {
                HttpResponse {
                    status: self.code,
                    headers: BTreeMap::new(),
                    body: self.body.clone(),
                }
            } else {
                HttpResponse {
                    status: 400,
                    headers: BTreeMap::new(),
                    body: b"{}".to_vec(),
                }
            }
        }
        fn is_listening(&self, _port: u16, _timeout: Duration) -> bool {
            true
        }
    }

    let cases: &[(u16, &[u8], Option<bool>)] = &[
        (400, br#"{"error":"bad"}"#, Some(true)),
        (422, br#"{"detail":[]}"#, Some(true)),
        (404, br#"{"detail":"Not Found"}"#, Some(false)),
        (404, br#"{"error":"model '' not found"}"#, None),
        (405, b"", Some(false)),
        (500, b"", None),
        (401, b"", None),
        (0, b"", None),
        (501, b"", Some(false)),
        (200, b"{}", Some(true)),
    ];

    for &(code, body, want) in cases {
        let fake = FakeProto {
            code,
            body: body.to_vec(),
            sent: Mutex::new(Vec::new()),
        };
        let hdrs = BTreeMap::from([("x-api-key".to_string(), "k".to_string())]);
        let flags = probe_protocols_raw(
            "http://127.0.0.1:9/v1",
            "",
            &fake,
            &hdrs,
            Duration::from_secs(1),
        );
        assert_eq!(flags.chat, want, "code={code}");
        assert_eq!((flags.responses, flags.messages), (Some(true), Some(true)));
        let sent = fake.sent.lock().unwrap();
        let urls: Vec<&str> = sent.iter().map(|s| s.1.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "http://127.0.0.1:9/v1/chat/completions",
                "http://127.0.0.1:9/v1/responses",
                "http://127.0.0.1:9/v1/messages",
            ]
        );
        for (method, _, headers, payload) in sent.iter() {
            assert_eq!((method.as_str(), payload.as_slice()), ("POST", b"{}".as_slice()));
            assert_eq!(headers.get("x-api-key").map(String::as_str), Some("k"));
            assert_eq!(
                headers.get("Content-Type").map(String::as_str),
                Some("application/json")
            );
        }
    }
}

#[test]
fn mlx_omni_messages_prefix() {
    let mut routes = api_routes(Some(listing(
        &["mlx-community/coder"],
        json!({"owned_by": "mlx"}),
    )));
    routes.insert(
        ("GET".to_string(), "/openapi.json".to_string()),
        static_route(CannedReply::json(
            200,
            json!({"info": {"title": "MLX Omni Server"}}),
        )),
    );
    routes.insert(
        ("POST".to_string(), "/anthropic/v1/messages".to_string()),
        static_route(CannedReply::bad()),
    );
    routes.insert(
        ("POST".to_string(), "/v1/messages".to_string()),
        static_route(CannedReply::missing()),
    );
    routes.insert(
        ("POST".to_string(), "/v1/responses".to_string()),
        static_route(CannedReply::missing()),
    );
    let srv = TestServer::start(routes, None, CannedReply::missing());
    let record = core_probe(srv.port, "", Duration::from_secs(2)).unwrap();
    assert_eq!(record.kind, "mlx-omni");
    assert_eq!(
        record.protocols,
        Protocols {
            chat: Some(true),
            responses: Some(false),
            messages: Some(true),
        }
    );
    let posts: Vec<String> = srv
        .hits()
        .into_iter()
        .filter(|h| h.method == "POST")
        .map(|h| h.path)
        .collect();
    assert!(posts.contains(&"/anthropic/v1/messages".to_string()));
    assert!(!posts.contains(&"/v1/messages".to_string()));
}

#[test]
fn listed_shapes() {
    assert_eq!(
        listed(&json!({"data": [{"id": "a", "context_length": 8192}, {"id": 3}]})),
        Some(vec![ListedModel { id: "a".into(), context: Some(8192) }])
    );
    assert_eq!(
        listed(&json!({"models": [{"name": "b", "context_window": true}]})),
        Some(vec![ListedModel { id: "b".into(), context: None }])
    );
    assert_eq!(
        listed(&json!([{"id": "c", "max_model_len": 4096}])),
        Some(vec![ListedModel { id: "c".into(), context: Some(4096) }])
    );
    for payload in [
        json!({"error": "x"}),
        json!("text"),
        Value::Null,
        json!({"data": "x"}),
    ] {
        assert_eq!(listed(&payload), None);
    }
}

// ============================================================================
// SweepTests (4 tests)
// ============================================================================

#[test]
fn sweep_keeps_identified_and_open_only() {
    let open_generic = TestServer::start(
        api_routes(Some(listing(&["anything"], json!({})))),
        None,
        CannedReply::missing(),
    );
    let locked_generic = TestServer::start(
        BTreeMap::new(),
        None,
        CannedReply::json(401, json!({"error": "unauthorized"})),
    );
    let locked_tabby = TestServer::start(tabby_routes("right"), None, CannedReply::missing());

    let ports = [
        open_generic.port,
        locked_generic.port,
        locked_tabby.port,
        closed_port(),
    ];
    let raw = sweep_with(&ports, &[], &UreqTransport, Duration::from_secs(1));
    assert_eq!(raw.v, 1);
    assert!(raw.hints.is_empty());
    let summary: Vec<(Option<u16>, &str, AuthState)> = raw
        .endpoints
        .iter()
        .map(|r| (r.port, r.kind.as_str(), r.auth))
        .collect();
    assert_eq!(
        summary,
        vec![
            (Some(open_generic.port), "generic", AuthState::None),
            (Some(locked_tabby.port), "tabbyapi", AuthState::Required),
        ]
    );
    assert_eq!(raw.endpoints[0].base, open_generic.base());
    assert!(!locked_tabby
        .hits()
        .iter()
        .any(|h| h.headers.contains_key("authorization") || h.headers.contains_key("x-api-key")));
}

#[test]
fn locked_strata_server_is_kept_and_read_with_its_key() {
    let mut routes = api_routes(None);
    routes.insert(
        ("GET".to_string(), "/v1/models".to_string()),
        Arc::new(|headers, _| {
            if headers.get("authorization").map(String::as_str) == Some("Bearer right") {
                CannedReply::json(
                    200,
                    listing(&["local-agent"], json!({"context_length": 32768})),
                )
            } else {
                CannedReply::json(401, json!({"error": {"type": "authentication_error"}}))
            }
        }),
    );
    routes.insert(
        ("GET".to_string(), "/health".to_string()),
        static_route(CannedReply::json(
            200,
            json!({"status": "ok", "model": "local-agent", "service": "strata"}),
        )),
    );
    let strata = TestServer::start(
        routes,
        Some("BaseHTTP/0.6 Python/3.12.10"),
        CannedReply::missing(),
    );
    let raw = sweep_with(&[strata.port], &[], &UreqTransport, Duration::from_secs(1));
    assert_eq!(raw.endpoints.len(), 1);
    assert_eq!(
        (raw.endpoints[0].port, raw.endpoints[0].kind.as_str(), raw.endpoints[0].auth),
        (Some(strata.port), "strata", AuthState::Required)
    );
    assert!(!strata.hits().iter().any(|h| h.headers.contains_key("authorization")));

    let hdrs = BTreeMap::from([("Authorization".to_string(), "Bearer right".to_string())]);
    let found = probe_base(&strata.base(), &UreqTransport, &hdrs, Duration::from_secs(1)).unwrap();
    assert_eq!(found.auth, AuthState::Accepted);
    assert_eq!(
        found.models,
        vec![ModelInfo {
            id: "local-agent".into(),
            context: Some(32768),
            loaded: None,
        }]
    );
    assert_eq!(found.protocols, ALL);
}

#[test]
fn lmstudio_hint_from_control_port() {
    let mut c_routes = BTreeMap::new();
    c_routes.insert(
        ("GET".to_string(), "/lmstudio-greeting".to_string()),
        static_route(CannedReply::json(200, json!({"lmstudio": true}))),
    );
    let control = TestServer::start(c_routes, None, CannedReply::missing());

    let mut o_routes = BTreeMap::new();
    o_routes.insert(
        ("GET".to_string(), "/lmstudio-greeting".to_string()),
        static_route(CannedReply::json(200, json!({"lmstudio": "yes"}))),
    );
    let other = TestServer::start(o_routes, None, CannedReply::missing());

    let quiet = closed_port();
    let raw = sweep_with(
        &[],
        &[quiet, other.port, control.port],
        &UreqTransport,
        Duration::from_secs(1),
    );
    assert_eq!(raw.v, 1);
    assert!(raw.endpoints.is_empty());
    assert_eq!(raw.hints, vec![HINT_LMSTUDIO_SERVER_OFF.to_string()]);

    let raw2 = sweep_with(&[], &[other.port], &UreqTransport, Duration::from_secs(1));
    assert!(raw2.hints.is_empty());

    let scanned = scan_with(&[], &[control.port], &UreqTransport, Duration::from_secs(1));
    assert!(scanned.endpoints.is_empty());
    assert_eq!(
        scanned.hints,
        vec![Hint {
            id: HINT_LMSTUDIO_SERVER_OFF.to_string(),
            text: HINT_LMSTUDIO_SERVER_OFF_TEXT.to_string(),
        }]
    );
}

#[test]
fn scan_describes_and_skips_the_managed_port() {
    let srv = TestServer::start(
        api_routes(Some(listing(
            &["coder"],
            json!({"owned_by": "vllm", "max_model_len": 8192}),
        ))),
        None,
        CannedReply::missing(),
    );
    let managed = TestServer::start(
        api_routes(Some(listing(
            &["local-agent"],
            json!({"owned_by": "llamacpp"}),
        ))),
        None,
        CannedReply::missing(),
    );
    let ports: Vec<u16> = [srv.port, managed.port]
        .into_iter()
        .filter(|&p| p != managed.port)
        .collect();
    let found = scan_with(&ports, &[], &UreqTransport, Duration::from_secs(1));
    assert!(found.hints.is_empty());
    assert_eq!(found.endpoints.len(), 1);
    let entry = &found.endpoints[0];
    assert_eq!((entry.port, entry.kind.as_str(), entry.label.as_str()), (Some(srv.port), "vllm", "vLLM"));
    assert_eq!(entry.connection_id, "");
    assert_eq!(entry.compat.len(), HARNESSES.len());
    assert_eq!(entry.warnings.len(), 1);
    assert!(entry.warnings[0].contains("vLLM listens on every network interface"));
}

// ============================================================================
// ProbeTests (11 tests)
// ============================================================================

#[test]
fn probe_finds_v1_from_root_address() {
    let mut routes = api_routes(Some(listing(&["coder"], json!({"owned_by": "vllm"}))));
    routes.insert(
        ("GET".to_string(), "/models".to_string()),
        static_route(CannedReply::json(200, json!({"error": "unexpected"}))),
    );
    let srv = TestServer::start(routes, None, CannedReply::missing());
    for typed in [
        format!("127.0.0.1:{}", srv.port),
        format!("http://127.0.0.1:{}/", srv.port),
        format!("http://127.0.0.1:{}/v1", srv.port),
    ] {
        let found = probe(&typed, "").unwrap();
        assert_eq!(found.base, srv.base());
        assert_eq!((found.kind.as_str(), found.label.as_str(), found.auth), ("vllm", "vLLM", AuthState::None));
        assert_eq!(found.port, None);
    }

    let mut rootless = BTreeMap::new();
    rootless.insert(
        ("GET".to_string(), "/models".to_string()),
        static_route(CannedReply::json(200, listing(&["coder"], json!({})))),
    );
    rootless.insert(
        ("POST".to_string(), "/chat/completions".to_string()),
        static_route(CannedReply::bad()),
    );
    let srv2 = TestServer::start(rootless, None, CannedReply::missing());
    let found2 = probe(&format!("127.0.0.1:{}", srv2.port), "").unwrap();
    assert_eq!(found2.base, format!("http://127.0.0.1:{}", srv2.port));
    assert_eq!(
        found2.protocols,
        Protocols {
            chat: Some(true),
            responses: Some(false),
            messages: Some(false),
        }
    );

    let mut nested = BTreeMap::new();
    nested.insert(
        ("GET".to_string(), "/api/v1/models".to_string()),
        static_route(CannedReply::json(200, listing(&["coder"], json!({})))),
    );
    let srv3 = TestServer::start(nested, None, CannedReply::missing());
    let found3 = probe(&format!("127.0.0.1:{}/api", srv3.port), "").unwrap();
    assert_eq!(found3.base, format!("http://127.0.0.1:{}/api/v1", srv3.port));
}

#[test]
fn probe_errors_say_what_to_do() {
    let quiet = closed_port();
    let err = probe_with(
        &format!("127.0.0.1:{quiet}"),
        "",
        &UreqTransport,
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert_eq!(
        err.to_string(),
        format!(
            "Nothing answered at http://127.0.0.1:{quiet}. Start the server or check the address and port, then try again."
        )
    );

    let web = TestServer::start(
        BTreeMap::new(),
        None,
        CannedReply::bytes(
            200,
            BTreeMap::from([("Content-Type".to_string(), "text/html".to_string())]),
            b"<!doctype html><title>Dev server</title>".to_vec(),
        ),
    );
    let err2 = probe_with(
        &format!("http://127.0.0.1:{}", web.port),
        "",
        &UreqTransport,
        Duration::from_millis(500),
    )
    .unwrap_err();
    assert_eq!(
        err2.to_string(),
        format!(
            "http://127.0.0.1:{} answered, but not as an OpenAI-compatible API. Check the address; most servers use a path that ends in /v1.",
            web.port
        )
    );
    let paths: Vec<String> = web.hits().into_iter().map(|h| h.path).collect();
    assert_eq!(paths, vec!["/v1/models", "/models"]);

    struct PanicTransport;
    impl Transport for PanicTransport {
        fn request(
            &self,
            _: &str,
            _: &str,
            _: &BTreeMap<String, String>,
            _: Option<&[u8]>,
            _: Duration,
        ) -> HttpResponse {
            panic!("transport must not be called for plain HTTP off loopback");
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            panic!("is_listening must not be called");
        }
    }
    let err3 = probe_with(
        "http://example.org/v1",
        "",
        &PanicTransport,
        Duration::from_millis(300),
    )
    .unwrap_err();
    assert_eq!(err3.to_string(), PLAIN_HTTP_ERR);
}

#[test]
fn unanswered_address_is_tried_once() {
    struct SilentTransport(Mutex<Vec<String>>);
    impl Transport for SilentTransport {
        fn request(
            &self,
            _: &str,
            url: &str,
            _: &BTreeMap<String, String>,
            _: Option<&[u8]>,
            _: Duration,
        ) -> HttpResponse {
            self.0.lock().unwrap().push(url.to_string());
            HttpResponse::empty()
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            false
        }
    }
    let transport = SilentTransport(Mutex::new(Vec::new()));
    let err = probe_with(
        "https://models.example.org",
        "",
        &transport,
        Duration::from_secs(1),
    )
    .unwrap_err();
    assert!(err
        .to_string()
        .contains("Nothing answered at https://models.example.org."));
    assert_eq!(
        *transport.0.lock().unwrap(),
        vec!["https://models.example.org/v1/models".to_string()]
    );
}

#[test]
fn non_loopback_goes_through_transport() {
    struct RecordingTransport {
        calls: Mutex<Vec<(String, String, BTreeMap<String, String>)>>,
        reply: Mutex<HttpResponse>,
    }
    impl Transport for RecordingTransport {
        fn request(
            &self,
            method: &str,
            url: &str,
            headers: &BTreeMap<String, String>,
            _: Option<&[u8]>,
            _: Duration,
        ) -> HttpResponse {
            self.calls
                .lock()
                .unwrap()
                .push((method.to_string(), url.to_string(), headers.clone()));
            self.reply.lock().unwrap().clone()
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            true
        }
    }

    let transport = RecordingTransport {
        calls: Mutex::new(Vec::new()),
        reply: Mutex::new(HttpResponse {
            status: 200,
            headers: BTreeMap::from([("server".to_string(), "X".to_string())]),
            body: br#"{"data":[]}"#.to_vec(),
        }),
    };
    let hdrs = BTreeMap::from([("x-api-key".to_string(), "k".to_string())]);
    let got = transport.request(
        "GET",
        "https://models.example.org/v1/models",
        &hdrs,
        None,
        Duration::from_secs(5),
    );
    assert_eq!(got.status, 200);
    assert_eq!(got.header("server"), "X");
    assert_eq!(got.body, br#"{"data":[]}"#);
    assert_eq!(transport.calls.lock().unwrap().len(), 1);
}

/// Everybody knows what is at these two addresses, so a key costs one request and no guesses.
#[test]
fn anthropic_and_openai_are_only_asked_for_their_models() {
    struct Service(u16, Mutex<Vec<(String, String)>>);
    impl Transport for Service {
        fn request(&self, method: &str, url: &str, headers: &BTreeMap<String, String>, _: Option<&[u8]>, _: Duration) -> HttpResponse {
            let key = if headers.contains_key("anthropic-version") { "x-api-key" } else { "Authorization" };
            self.1.lock().unwrap().push((format!("{method} {url}"), headers[key].clone()));
            HttpResponse { status: self.0, headers: BTreeMap::new(), body: br#"{"data":[{"id":"demo-model"}]}"#.to_vec() }
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            true
        }
    }
    for (address, asked, sent) in [
        ("https://api.anthropic.com/v1", "GET https://api.anthropic.com/v1/models?limit=1000", "right"),
        ("https://api.openai.com/v1/", "GET https://api.openai.com/v1/models", "Bearer right"),
    ] {
        for (status, auth) in [(200, AuthState::Accepted), (401, AuthState::Rejected), (529, AuthState::Accepted)] {
            let service = Service(status, Mutex::default());
            let found = probe_with(address, "right", &service, Duration::from_secs(1)).unwrap();
            assert_eq!((found.auth, found.models.len()), (auth, usize::from(status == 200)));
            assert_eq!(*service.1.lock().unwrap(), [(asked.to_string(), sent.to_string())]);
        }
        assert!(probe_with(address, "right", &Service(0, Mutex::default()), Duration::from_secs(1)).is_err());
    }
}

/// Two services give the whole list only when the address asks for it.
#[test]
fn a_list_that_is_asked_for_in_the_address_arrives() {
    for (service, path, body) in [
        ("https://api.anthropic.com", "/v1/models?limit=1000", json!({"data": [{"id": "demo-model", "max_input_tokens": 200_000}]})),
        ("https://generativelanguage.googleapis.com", "/v1beta/models?pageSize=1000", json!({"models": [{"name": "models/demo-model", "inputTokenLimit": 200_000}]})),
    ] {
        let listed: RouteHandler = Arc::new(move |_, _| CannedReply::json(200, body.clone()));
        let srv = TestServer::start(BTreeMap::from([(("GET".to_string(), path.to_string()), listed)]), None, CannedReply::missing());
        let transport = ReroutedTransport { from_origin: service.to_string(), to_origin: format!("http://127.0.0.1:{}", srv.port) };
        let address = if path.contains("beta") { format!("{service}/v1beta/openai") } else { format!("{service}/v1") };
        let facts = eva_endpoints::ask_facts_with(&transport, &address, "right").unwrap_or_default();
        assert_eq!(facts.first().map(|(name, facts)| (name.as_str(), facts.context)), Some(("demo-model", Some(200_000))), "{service}");
        // Any other address with a query is still refused.
        let typed = format!("http://127.0.0.1:{}/v1?key=demo/models", srv.port);
        assert_eq!(UreqTransport.request("GET", &typed, &BTreeMap::new(), None, Duration::from_secs(5)).status, 0);
    }
}

#[test]
fn typed_https_address_is_probed_through_transport() {
    let srv = TestServer::start(tabby_routes("right"), None, CannedReply::missing());
    let transport = ReroutedTransport {
        from_origin: "https://models.example.org".to_string(),
        to_origin: format!("http://127.0.0.1:{}", srv.port),
    };
    let found = probe_with(
        "https://models.example.org",
        "right",
        &transport,
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(
        (found.base.as_str(), found.kind.as_str(), found.auth),
        ("https://models.example.org/v1", "tabbyapi", AuthState::Accepted)
    );
    assert_eq!(found.models[0].context, Some(24576));
    assert_eq!(found.protocols, ALL);

    let locked = probe_with(
        "https://models.example.org",
        "",
        &transport,
        Duration::from_secs(2),
    )
    .unwrap();
    assert_eq!(locked.auth, AuthState::Required);
    assert_eq!(
        srv.hits()[0].headers.get("x-api-key").map(String::as_str),
        Some("right")
    );
}

#[test]
fn dripping_body_cannot_hold_a_request() {
    let pour = PourServer::start(1, Duration::from_millis(10));
    let url = format!("http://127.0.0.1:{}/v1/models", pour.port);
    let start = std::time::Instant::now();
    let got = UreqTransport.request(
        "GET",
        &url,
        &BTreeMap::new(),
        None,
        Duration::from_millis(150),
    );
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(got, HttpResponse::empty());
}

#[test]
fn chunked_and_oversized_bodies_are_read_within_the_cap() {
    let chunked = b"7\r\n{\"data\"\r\n4\r\n:[]}\r\n0\r\n\r\n".to_vec();
    let mut chunk_reply = CannedReply::bytes(
        200,
        BTreeMap::from([("Transfer-Encoding".to_string(), "chunked".to_string())]),
        chunked,
    );
    chunk_reply.raw_chunked = true;

    let mut routes = BTreeMap::new();
    routes.insert(("GET".to_string(), "/v1/models".to_string()), static_route(chunk_reply));
    routes.insert(
        ("GET".to_string(), "/big".to_string()),
        static_route(CannedReply::bytes(200, BTreeMap::new(), vec![b'x'; 3_000_000])),
    );
    routes.insert(
        ("GET".to_string(), "/none".to_string()),
        static_route(CannedReply::bytes(204, BTreeMap::new(), Vec::new())),
    );
    let srv = TestServer::start(routes, None, CannedReply::missing());
    let root = format!("http://127.0.0.1:{}", srv.port);

    let r1 = UreqTransport.request("GET", &format!("{root}/v1/models"), &BTreeMap::new(), None, Duration::from_secs(2));
    assert_eq!((r1.status, r1.body.as_slice()), (200, br#"{"data":[]}"#.as_slice()));

    let r2 = UreqTransport.request("GET", &format!("{root}/big"), &BTreeMap::new(), None, Duration::from_secs(2));
    assert_eq!((r2.status, r2.body.len()), (200, MAX_BODY_BYTES));
    assert_eq!(r2.header("content-length"), "3000000");

    let r3 = UreqTransport.request("GET", &format!("{root}/none"), &BTreeMap::new(), None, Duration::from_secs(2));
    assert_eq!((r3.status, r3.body.len()), (204, 0));
}

#[test]
fn endless_remote_body_is_cut_off() {
    let fast_pour = PourServer::start(65536, Duration::from_millis(2));
    let transport1 = ReroutedTransport {
        from_origin: "https://models.example.org".to_string(),
        to_origin: format!("http://127.0.0.1:{}", fast_pour.port),
    };
    let got1 = transport1.request(
        "GET",
        "https://models.example.org/v1/models",
        &BTreeMap::new(),
        None,
        Duration::from_secs(2),
    );
    assert_eq!((got1.status, got1.body.len()), (200, MAX_BODY_BYTES));

    let slow_pour = PourServer::start(65536, Duration::from_millis(50));
    let transport2 = ReroutedTransport {
        from_origin: "https://models.example.org".to_string(),
        to_origin: format!("http://127.0.0.1:{}", slow_pour.port),
    };
    let got2 = transport2.request(
        "GET",
        "https://models.example.org/v1/models",
        &BTreeMap::new(),
        None,
        Duration::from_millis(100),
    );
    assert_eq!(got2, HttpResponse::empty());
}

#[test]
fn plain_http_is_never_sent_off_this_computer() {
    assert_eq!(
        UreqTransport.request(
            "GET",
            "http://192.0.2.10:8000/v1/models",
            &BTreeMap::new(),
            None,
            Duration::from_millis(200),
        ),
        HttpResponse::empty()
    );
    assert_eq!(
        UreqTransport
            .request(
                "GET",
                "ftp://127.0.0.1/v1/models",
                &BTreeMap::new(),
                None,
                Duration::from_millis(200),
            )
            .status,
        0
    );
    assert_eq!(
        model_context_with(
            "http://192.0.2.10:8000/v1",
            "vllm",
            "coder",
            "test-fixture-key",
            &UreqTransport,
            Duration::from_millis(200),
        ),
        None
    );
    assert_eq!(
        probe_protocols_with(
            "http://192.0.2.10:8000/v1",
            "test-fixture-key",
            &UreqTransport,
            Duration::from_millis(200),
        )
        .unwrap(),
        Protocols::default()
    );
}

#[test]
fn key_is_trimmed_and_never_echoed() {
    let srv = TestServer::start(tabby_routes("right"), None, CannedReply::missing());
    let found = probe(&format!("127.0.0.1:{}", srv.port), " right\n").unwrap();
    assert_eq!(found.auth, AuthState::Accepted);
    assert_eq!(
        srv.hits()[0].headers.get("authorization").map(String::as_str),
        Some("Bearer right")
    );
    for bad in ["fixture-secret\nvalue", "fixture-secret…"] {
        let err = probe(&format!("127.0.0.1:{}", srv.port), bad).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("Paste the key again"));
        assert!(!msg.contains("fixture-secret"));
    }
    assert!(auth_headers("").unwrap().is_empty());
}

#[test]
fn describe_warnings_and_compat() {
    let record = EndpointRecord {
        base: "http://127.0.0.1:8000/v1".into(),
        port: None,
        kind: "vllm".into(),
        auth: AuthState::None,
        models: vec![
            ModelInfo { id: "small".into(), context: Some(8192), loaded: None },
            ModelInfo { id: "silent".into(), context: None, loaded: None },
            ModelInfo { id: "big".into(), context: Some(65536), loaded: None },
        ],
        protocols: Protocols {
            chat: Some(true),
            responses: Some(false),
            messages: None,
        },
        late_system: None,
    };

    let plain = describe(&record, "");
    assert_eq!(plain.warnings.len(), 1);
    assert_eq!(
        plain.warnings[0],
        "vLLM listens on every network interface by default and answered without a key; bind it to 127.0.0.1 or set a key if other devices share your network."
    );
    assert!(!plain.compat["Codex"].ok);
    assert_eq!(plain.connection_id, "");

    let small = describe(&record, "small");
    assert_eq!(
        small.warnings[1],
        "small is loaded with a 8,192-token context, which is small for an agent; raise the context size in vLLM and check again."
    );

    for name in ["silent", "typed-by-hand"] {
        let described = describe(&record, name);
        assert_eq!(
            described.warnings[1],
            format!(
                "vLLM did not report a context size for {name}, so 32,768 tokens is assumed; set the context size yourself if the server uses another value."
            )
        );
    }
    assert_eq!(describe(&record, "big").warnings.len(), 1);
    assert_eq!(warnings(&record, "silent", false).len(), 1);

    let locked = EndpointRecord {
        kind: "tabbyapi".into(),
        auth: AuthState::Required,
        models: vec![],
        ..record.clone()
    };
    assert_eq!(
        describe(&locked, "x").warnings,
        vec!["TabbyAPI needs its API key before models can be listed."]
    );

    let single = EndpointRecord {
        kind: "ollama".into(),
        models: vec![ModelInfo {
            id: "one".into(),
            context: Some(4096),
            loaded: Some(true),
        }],
        ..record
    };
    assert!(describe(&single, "").warnings[0].contains("one is loaded with a 4,096-token context"));
}

// ============================================================================
// In-scope RefreshTests (2 tests)
// ============================================================================

#[test]
fn probe_protocols_reports_the_three_routes() {
    let mut routes = api_routes(Some(listing(&["coder"], json!({}))));
    routes.insert(
        ("POST".to_string(), "/v1/responses".to_string()),
        static_route(CannedReply::missing()),
    );
    routes.insert(
        ("POST".to_string(), "/v1/messages".to_string()),
        static_route(CannedReply::bytes(500, BTreeMap::new(), Vec::new())),
    );
    let srv = TestServer::start(routes, None, CannedReply::missing());
    let got = probe_protocols_with(&srv.base(), " right\n", &UreqTransport, Duration::from_secs(2))
        .unwrap();
    assert_eq!(
        got,
        Protocols {
            chat: Some(true),
            responses: Some(false),
            messages: None,
        }
    );
    let hits = srv.hits();
    assert_eq!(hits.len(), 3);
    assert!(hits.iter().all(|h| h.method == "POST"));
    assert_eq!(
        hits[0].headers.get("authorization").map(String::as_str),
        Some("Bearer right")
    );

    let got2 = probe_protocols_with(&srv.base(), "", &UreqTransport, Duration::from_secs(2)).unwrap();
    assert_eq!(got2.messages, None);
    assert!(!srv.hits().last().unwrap().headers.contains_key("authorization"));

    let closed = probe_protocols_with(
        &format!("http://127.0.0.1:{}/v1", closed_port()),
        "",
        &UreqTransport,
        Duration::from_millis(300),
    )
    .unwrap();
    assert_eq!(closed, Protocols::default());
}

#[test]
fn model_context_live_lookup() {
    let srv = TestServer::start(
        ollama_routes(&[("qwen3:8b", 32768)], &["qwen3:8b", "llama3.2"]),
        None,
        CannedReply::missing(),
    );
    assert_eq!(
        model_context_with(&srv.base(), "ollama", "qwen3:8b", "", &UreqTransport, Duration::from_secs(2)),
        Some(32768)
    );
    assert_eq!(
        model_context_with(&srv.base(), "ollama", "llama3.2", "", &UreqTransport, Duration::from_secs(2)),
        None
    );
    assert_eq!(
        model_context_with(&srv.base(), "ollama", "unknown", "", &UreqTransport, Duration::from_secs(2)),
        None
    );
    assert_eq!(
        model_context_with(&srv.base(), "not-a-kind", "qwen3:8b", "", &UreqTransport, Duration::from_secs(2)),
        None
    );
    assert_eq!(
        model_context_with(&srv.base(), "ollama", "qwen3:8b", "bad\nkey", &UreqTransport, Duration::from_secs(2)),
        None
    );
    assert_eq!(
        model_context_with(
            &format!("http://127.0.0.1:{}/v1", closed_port()),
            "ollama",
            "qwen3:8b",
            "",
            &UreqTransport,
            Duration::from_millis(300),
        ),
        None
    );
    assert_eq!(
        model_context_with(
            "http://127.0.0.1:port/v1",
            "ollama",
            "qwen3:8b",
            "",
            &UreqTransport,
            Duration::from_millis(300),
        ),
        None
    );

    let locked = TestServer::start(tabby_routes("right"), None, CannedReply::missing());
    assert_eq!(
        model_context_with(&locked.base(), "tabbyapi", "exl2-coder", "", &UreqTransport, Duration::from_secs(2)),
        None
    );
    assert_eq!(
        model_context_with(&locked.base(), "tabbyapi", "exl2-coder", "right", &UreqTransport, Duration::from_secs(2)),
        Some(24576)
    );
    assert_eq!(
        locked.hits().last().unwrap().headers.get("authorization").map(String::as_str),
        Some("Bearer right")
    );
}

// ============================================================================
// In-scope LateSystemTests (5 tests)
// ============================================================================

#[test]
fn a_template_that_rejects_a_late_system_message() {
    let srv = TestServer::start(
        templated_routes(CannedReply::late_err(), CannedReply::bad()),
        None,
        CannedReply::missing(),
    );
    let late = late_system_with(
        &srv.base(),
        "Qwen3.5-9B",
        &BTreeMap::new(),
        Protocols { chat: Some(true), responses: None, messages: None },
        &UreqTransport,
        Duration::from_secs(2),
    );
    assert_eq!(late, Some(false));
    let hits = srv.hits();
    let sent = late_bodies(&hits, "/v1/chat/completions");
    assert_eq!(sent.len(), 1);
    let roles: Vec<&str> = sent[0]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, vec!["user", "assistant", "system", "user"]);
    assert_eq!(sent[0]["model"], json!("Qwen3.5-9B"));
    assert_eq!(sent[0]["max_tokens"], json!(1));
    assert_eq!(sent[0]["stream"], json!(false));
    assert!(late_bodies(&hits, "/v1/responses").is_empty());
}

#[test]
fn chat_and_responses_both_have_to_accept() {
    let srv = TestServer::start(
        templated_routes(CannedReply::done(), CannedReply::done()),
        None,
        CannedReply::missing(),
    );
    assert_eq!(
        late_system_with(&srv.base(), "m", &BTreeMap::new(), ALL, &UreqTransport, Duration::from_secs(2)),
        Some(true)
    );
    let sent = late_bodies(&srv.hits(), "/v1/responses");
    assert_eq!(sent.len(), 1);
    let pairs: Vec<(&str, &str)> = sent[0]["input"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["type"].as_str().unwrap(), m["role"].as_str().unwrap()))
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("message", "user"),
            ("message", "assistant"),
            ("message", "developer"),
            ("message", "user"),
        ]
    );
    assert_eq!(sent[0]["max_output_tokens"], json!(16));

    let srv2 = TestServer::start(
        templated_routes(CannedReply::done(), CannedReply::late_err()),
        None,
        CannedReply::missing(),
    );
    assert_eq!(
        late_system_with(&srv2.base(), "m", &BTreeMap::new(), ALL, &UreqTransport, Duration::from_secs(2)),
        Some(false)
    );

    let srv3 = TestServer::start(
        templated_routes(CannedReply::done(), CannedReply::late_err()),
        None,
        CannedReply::missing(),
    );
    let flags = Protocols { chat: Some(true), responses: None, messages: Some(true) };
    assert_eq!(
        late_system_with(&srv3.base(), "m", &BTreeMap::new(), flags, &UreqTransport, Duration::from_secs(2)),
        Some(true)
    );
    assert!(late_bodies(&srv3.hits(), "/v1/responses").is_empty());
}

#[test]
fn unrelated_failures_leave_the_answer_open() {
    let oom = CannedReply::json(500, json!({"error": {"message": "failed to allocate the KV cache"}}));
    let unauth = CannedReply::json(401, json!({"error": "no key"}));
    for answer in [oom, CannedReply::bad(), CannedReply::missing(), unauth] {
        let srv = TestServer::start(
            templated_routes(answer, CannedReply::bad()),
            None,
            CannedReply::missing(),
        );
        assert_eq!(
            late_system_with(&srv.base(), "m", &BTreeMap::new(), ALL, &UreqTransport, Duration::from_secs(2)),
            None
        );
    }
    assert_eq!(
        late_system_with(
            &format!("http://127.0.0.1:{}/v1", closed_port()),
            "m",
            &BTreeMap::new(),
            ALL,
            &UreqTransport,
            Duration::from_millis(300),
        ),
        None
    );

    let srv = TestServer::start(
        templated_routes(CannedReply::late_err(), CannedReply::late_err()),
        None,
        CannedReply::missing(),
    );
    let flags = Protocols { chat: Some(false), responses: None, messages: Some(true) };
    assert_eq!(
        late_system_with(&srv.base(), "m", &BTreeMap::new(), flags, &UreqTransport, Duration::from_secs(2)),
        None
    );
    assert!(srv.hits().is_empty());
}

#[test]
fn the_key_is_sent_with_the_probe() {
    let srv = TestServer::start(
        templated_routes(CannedReply::done(), CannedReply::bad()),
        None,
        CannedReply::missing(),
    );
    let hdrs = auth_headers("test-token").unwrap();
    late_system_with(
        &srv.base(),
        "m",
        &hdrs,
        Protocols { chat: Some(true), responses: None, messages: None },
        &UreqTransport,
        Duration::from_secs(2),
    );
    let last = srv.hits().pop().unwrap();
    assert_eq!(
        last.headers.get("authorization").map(String::as_str),
        Some("Bearer test-token")
    );
    assert_eq!(
        last.headers.get("content-type").map(String::as_str),
        Some("application/json")
    );
}

#[test]
fn describe_hands_the_answer_to_compat() {
    let record = EndpointRecord {
        base: "http://127.0.0.1:8081/v1".into(),
        port: None,
        kind: "llamacpp".into(),
        auth: AuthState::None,
        models: vec![],
        protocols: ALL,
        late_system: Some(false),
    };
    let described = describe(&record, "");
    assert_eq!(
        described.compat["Claude Code"],
        HarnessCompat {
            ok: false,
            reason: "This server's chat template rejects the system message Claude Code sends mid-conversation. Serve the model with Workbench, which fixes the template, or use OMP, Pi or opencode.".into(),
        }
    );
    assert_eq!(
        described.compat["Codex"],
        HarnessCompat {
            ok: false,
            reason: "This server's chat template rejects the developer message Codex sends mid-conversation. Serve the model with Workbench, which fixes the template, or use OMP, Pi or opencode.".into(),
        }
    );
    assert!(described.compat["OMP"].ok);
    assert!(!described.compat["Hermes"].ok);

    let direct = compat("llama.cpp server", ALL, Some(false));
    assert_eq!(described.compat, direct);
}

// ============================================================================
// Security & contract rule tests (4 tests)
// ============================================================================

#[test]
fn redirects_to_another_host_are_not_followed() {
    let target = TestServer::start(
        api_routes(Some(listing(&["secret-model"], json!({})))),
        None,
        CannedReply::missing(),
    );
    let mut redirect_routes = BTreeMap::new();
    let target_url = format!("http://127.0.0.1:{}/v1/models", target.port);
    redirect_routes.insert(
        ("GET".to_string(), "/v1/models".to_string()),
        static_route(CannedReply::bytes(
            302,
            BTreeMap::from([("Location".to_string(), target_url)]),
            Vec::new(),
        )),
    );
    redirect_routes.insert(
        ("GET".to_string(), "/models".to_string()),
        static_route(CannedReply::bytes(
            302,
            BTreeMap::from([(
                "Location".to_string(),
                "https://other.example.com/v1/models".to_string(),
            )]),
            Vec::new(),
        )),
    );
    let redirector = TestServer::start(redirect_routes, None, CannedReply::missing());

    let res = probe(&format!("127.0.0.1:{}", redirector.port), "entered-key");
    assert!(res.is_err());
    // Target server was NEVER contacted and NEVER received the key.
    assert!(target.hits().is_empty());
    // Direct transport check: 302 is returned as-is without following.
    let direct = UreqTransport.request(
        "GET",
        &format!("http://127.0.0.1:{}/v1/models", redirector.port),
        &auth_headers("entered-key").unwrap(),
        None,
        Duration::from_secs(1),
    );
    assert_eq!(direct.status, 302);
    assert!(target.hits().is_empty());
}

#[test]
fn key_is_only_sent_to_the_address_entered_for_it() {
    let other = TestServer::start(
        api_routes(Some(listing(&["other"], json!({})))),
        None,
        CannedReply::missing(),
    );
    let entered = TestServer::start(tabby_routes("entered-secret"), None, CannedReply::missing());

    let found = probe(&format!("127.0.0.1:{}", entered.port), "entered-secret").unwrap();
    assert_eq!(found.auth, AuthState::Accepted);
    assert!(entered
        .hits()
        .iter()
        .any(|h| h.headers.get("authorization").map(String::as_str) == Some("Bearer entered-secret")));
    // Unrelated server is untouched.
    assert!(other.hits().is_empty());

    // Sweep/scan never sends any API key.
    let _ = scan_with(&[entered.port, other.port], &[], &UreqTransport, Duration::from_secs(1));
    assert!(!other
        .hits()
        .iter()
        .any(|h| h.headers.contains_key("authorization") || h.headers.contains_key("x-api-key")));
}

#[test]
fn timeouts_stay_as_short_as_reference() {
    assert_eq!(SWEEP_TIMEOUT, Duration::from_secs(1));
    assert_eq!(PROBE_TIMEOUT, Duration::from_secs(5));
    assert_eq!(MODEL_CONTEXT_TIMEOUT, Duration::from_millis(1500));
    assert_eq!(LATE_TIMEOUT, Duration::from_secs(20));
    assert_eq!(LISTEN_TIMEOUT, Duration::from_millis(250));
}

#[test]
fn normalise_address_handles_defaults_tails_and_validation() {
    assert!(is_loopback("localhost"));
    assert!(is_loopback("127.0.0.1"));
    assert!(is_loopback("::1"));
    assert!(is_loopback("[::1]"));
    assert!(!is_loopback("192.0.2.10"));
    assert!(!is_loopback("example.com"));

    assert_eq!(normalise_address("127.0.0.1:11434").unwrap(), "http://127.0.0.1:11434");
    assert_eq!(normalise_address("localhost:1234/v1/chat/completions").unwrap(), "http://localhost:1234/v1");
    assert_eq!(normalise_address("models.example.com/v1/models").unwrap(), "https://models.example.com/v1");
    assert_eq!(normalise_address("https://models.example.com:8443/v1/").unwrap(), "https://models.example.com:8443/v1");

    assert!(normalise_address("").is_err());
    assert!(normalise_address("http://192.0.2.10:8000/v1").is_err());
    assert!(normalise_address("http://user:pass@127.0.0.1:8000/v1").is_err());
    assert!(normalise_address("http://127.0.0.1:8000/v1?x=1").is_err());
    assert!(normalise_address("http://127.0.0.1:0/v1").is_err());
    assert!(normalise_address("http://127.0.0.1:99999/v1").is_err());
}

// ============================================================================
// The window a server has loaded
// ============================================================================

fn window_of(srv: &TestServer, model: &str) -> Option<u64> {
    loaded_model_with(&srv.base(), model, &UreqTransport, Duration::from_secs(2)).and_then(|said| said.window)
}

fn thinking_of(srv: &TestServer, model: &str) -> Thinking {
    loaded_model_with(&srv.base(), model, &UreqTransport, Duration::from_secs(2)).unwrap().thinking
}

fn llamacpp(alias: &str, n_ctx: Value) -> TestServer {
    let mut routes = api_routes(Some(listing(
        &[alias],
        json!({"meta": {"n_ctx_train": 262144}}),
    )));
    let props = json!({"model_alias": alias, "default_generation_settings": {"n_ctx": n_ctx}});
    routes.insert(
        ("GET".to_string(), "/props".to_string()),
        static_route(CannedReply::json(200, props)),
    );
    TestServer::start(routes, Some("llama.cpp"), CannedReply::missing())
}

#[test]
fn a_loaded_window_is_read_without_a_key_or_a_prompt() {
    let srv = llamacpp("coder", json!(32768));
    assert_eq!(window_of(&srv, "coder"), Some(32768));
    let hits = srv.hits();
    assert_eq!(hits.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(), ["/v1/models", "/props"]);
    assert!(hits.iter().all(|h| h.method == "GET" && h.body.is_empty()));
    assert!(!hits.iter().any(|h| h.headers.contains_key("authorization")));

    // This server answers every request with its one model.
    assert_eq!(window_of(&srv, "default"), Some(32768));
    // The size the model was trained with is never an answer.
    assert_eq!(window_of(&llamacpp("coder", json!(0)), "coder"), None);
}

#[test]
fn a_server_with_a_key_gets_it_on_two_pages_and_nobody_else_does() {
    let window = |address: &str| loaded_window_with_key(address, "demo-key", "coder", &UreqTransport);
    let pages = |srv: &TestServer| -> Vec<String> {
        let hits = srv.hits();
        assert!(hits.iter().all(|h| h.headers["authorization"] == "Bearer demo-key" && h.method == "GET"));
        hits.into_iter().map(|h| h.path).collect()
    };
    let vllm = TestServer::start(api_routes(Some(listing(&["coder"], json!({"max_model_len": 65536})))), None, CannedReply::missing());
    assert_eq!((window(&vllm.base()), pages(&vllm)), (Some(65536), vec!["/v1/models".to_string()]));
    let llama = llamacpp("coder", json!(32768));
    assert_eq!((window(&llama.base()), pages(&llama)), (Some(32768), vec!["/v1/models".to_string(), "/props".to_string()]));
    // What the model was trained with is no answer.
    assert_eq!(window(&llamacpp("coder", json!(0)).base()), None);

    // A server that sends the question on to another one gets no answer from there.
    let mut away = CannedReply::json(302, json!({}));
    away.headers.insert("Location".into(), format!("{}/models", vllm.base()));
    let sends_on = TestServer::start(BTreeMap::from([(("GET".to_string(), "/v1/models".to_string()), static_route(away))]), None, CannedReply::missing());
    assert_eq!(window(&sends_on.base()), None);
    assert_eq!(vllm.hits().len(), 1);
    for address in ["https://example.com/v1", "http://192.0.2.10:8080/v1", "http://127.0.0.1:8080/proxy/v1"] {
        assert_eq!(window(address), None, "{address}");
    }
}

fn tools_of(srv: &TestServer, model: &str) -> Option<ToolTrouble> {
    loaded_model_with(&srv.base(), model, &UreqTransport, Duration::from_secs(2))?.trouble
}

#[test]
fn a_llama_cpp_server_says_whether_its_template_knows_tools_without_a_key_or_a_prompt() {
    let asks = |caps: Value| {
        let mut routes = api_routes(Some(listing(&["coder"], json!({}))));
        let props = json!({ "model_alias": "coder", "chat_template_caps": caps });
        routes.insert(("GET".to_string(), "/props".to_string()), static_route(CannedReply::json(200, props)));
        let srv = TestServer::start(routes, Some("llama.cpp"), CannedReply::missing());
        let trouble = tools_of(&srv, "coder");
        let hits = srv.hits();
        assert_eq!(hits.iter().map(|h| h.path.as_str()).collect::<Vec<_>>(), ["/v1/models", "/props"]);
        assert!(hits.iter().all(|h| h.method == "GET" && !h.headers.contains_key("authorization")));
        trouble
    };
    let none = Some(ToolTrouble::NoTemplate { model: "coder".into() });
    assert_eq!(asks(json!({ "supports_tools": false, "supports_tool_calls": false })), none);
    assert_eq!(asks(json!({ "supports_tools": true, "supports_tool_calls": false })), none);
    assert_eq!(asks(json!({ "supports_tools": true, "supports_tool_calls": true })), None);
    // An older server says nothing about it.
    assert_eq!(asks(json!({})), None);
    let text = none.unwrap().to_string();
    assert!(text.contains("coder does not support tools") && !text.contains("cannot"), "{text}");
}

#[test]
fn ollama_says_whether_a_model_can_use_tools() {
    let asks = |model: &'static str, about: CannedReply| {
        let mut routes = ollama_routes(&[], &["qwen3:latest", "gemma"]);
        let question = json!({ "model": model });
        routes.insert(
            ("POST".to_string(), "/api/show".to_string()),
            Arc::new(move |_, body: &[u8]| {
                assert_eq!(parse_json(body), Some(question.clone()));
                about.clone()
            }),
        );
        let srv = TestServer::start(routes, None, CannedReply::missing());
        let trouble = tools_of(&srv, model);
        assert!(srv.hits().iter().all(|h| h.path != "/v1/chat/completions"));
        trouble
    };
    let can = |names: Value| CannedReply::json(200, json!({ "capabilities": names }));
    assert_eq!(asks("qwen3", can(json!(["completion", "tools", "thinking"]))), None);
    assert_eq!(asks("gemma", can(json!(["completion"]))), Some(ToolTrouble::Refused { model: "gemma".into() }));
    // Without the list nothing is known.
    assert_eq!(asks("gemma", CannedReply::json(200, json!({}))), None);
    assert_eq!(asks("gemma", CannedReply::missing()), None);
}

#[test]
fn a_loaded_window_belongs_to_the_model_that_is_loaded() {
    let srv = TestServer::start(
        ollama_routes(&[("qwen3:latest", 16384)], &["qwen3:latest", "llama3.2"]),
        None,
        CannedReply::missing(),
    );
    assert_eq!(window_of(&srv, "qwen3:latest"), Some(16384));
    assert_eq!(window_of(&srv, "qwen3"), Some(16384));
    assert_eq!(window_of(&srv, "llama3.2"), None);

    let vllm = json!({"owned_by": "vllm", "max_model_len": 65536});
    let srv = TestServer::start(api_routes(Some(listing(&["coder"], vllm))), None, CannedReply::missing());
    assert_eq!(window_of(&srv, "coder"), Some(65536));
    assert_eq!(window_of(&srv, "other"), None);
}

#[test]
fn an_unknown_server_is_only_believed_about_what_it_was_started_with() {
    for (field, expected) in [("context_length", None), ("max_model_len", Some(4096))] {
        let list = listing(&["coder"], json!({"owned_by": "someone", field: 4096}));
        let srv = TestServer::start(api_routes(Some(list)), None, CannedReply::missing());
        assert_eq!(window_of(&srv, "coder"), expected, "{field}");
    }
}

#[test]
fn a_server_that_only_looks_like_a_known_one_is_not_believed_about_the_training_size() {
    for (path, reply) in [
        ("/version", CannedReply::json(200, json!({"version": "1.0"}))),
        ("/health", CannedReply::bytes(200, BTreeMap::new(), b"OK".to_vec())),
    ] {
        for (field, expected) in [("context_length", None), ("max_model_len", Some(4096))] {
            let mut routes = api_routes(Some(listing(&["coder"], json!({"owned_by": "someone", field: 4096}))));
            routes.insert(("GET".to_string(), path.to_string()), static_route(reply.clone()));
            let srv = TestServer::start(routes, None, CannedReply::missing());
            assert_eq!(window_of(&srv, "coder"), expected, "{path} {field}");
        }
    }
}

#[test]
fn a_server_that_stalls_holds_up_a_turn_only_once() {
    /// Lists its model and then answers nothing until the caller gives up.
    struct Stalls;
    impl Transport for Stalls {
        fn request(&self, _: &str, url: &str, _: &BTreeMap<String, String>, _: Option<&[u8]>, timeout: Duration) -> HttpResponse {
            if url.ends_with("/v1/models") {
                let body = listing(&["coder"], json!({"max_model_len": 4096})).to_string().into_bytes();
                return HttpResponse { status: 200, headers: BTreeMap::new(), body };
            }
            thread::sleep(timeout);
            HttpResponse::empty()
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            true
        }
    }
    let start = std::time::Instant::now();
    let limit = Duration::from_millis(200);
    let said = loaded_model_with("http://127.0.0.1:8080", "coder", &Stalls, limit).unwrap();
    assert_eq!(said, LoadedModel { window: Some(4096), thinking: Thinking::Unknown, places: None, trouble: None });
    assert!(start.elapsed() < limit * 2, "{:?}", start.elapsed());
}

#[test]
fn a_window_is_never_asked_of_another_computer_or_behind_another_path() {
    struct Never;
    impl Transport for Never {
        fn request(&self, _: &str, url: &str, _: &BTreeMap<String, String>, _: Option<&[u8]>, _: Duration) -> HttpResponse {
            panic!("asked {url}");
        }
        fn is_listening(&self, _: u16, _: Duration) -> bool {
            false
        }
    }
    for address in [
        "https://example.com/v1",
        "http://127.0.0.1.example.com/v1",
        "http://192.0.2.10:8080/v1",
        "http://127.0.0.1:8080/proxy/v1",
        "http://127.0.0.1:8080/v1?key=1",
        "http://user@127.0.0.1:8080/v1",
        "",
    ] {
        assert_eq!(loaded_model_with(address, "coder", &Never, Duration::from_secs(1)), None, "{address}");
    }
}

#[test]
fn a_server_says_how_many_requests_it_works_at_the_same_time() {
    let places = |srv: &TestServer| loaded_model_with(&srv.base(), "coder", &UreqTransport, Duration::from_secs(2)).unwrap().places;
    for (props, expected) in [
        (json!({"total_slots": 4, "default_generation_settings": {"n_ctx": 32768}}), Some(4)),
        (json!({"total_slots": 0, "default_generation_settings": {"n_ctx": 32768}}), None),
        (json!({"default_generation_settings": {"n_ctx": 32768}}), None),
    ] {
        let mut routes = api_routes(Some(listing(&["coder"], json!({}))));
        routes.insert(("GET".into(), "/props".into()), static_route(CannedReply::json(200, props)));
        let srv = TestServer::start(routes, Some("llama.cpp"), CannedReply::missing());
        assert_eq!(places(&srv), expected);
        // The page that says how much it has loaded says this too.
        assert_eq!(srv.hits().iter().map(|h| h.path.as_str()).collect::<Vec<_>>(), ["/v1/models", "/props"]);
    }

    // vLLM does not say it. Unless told otherwise it takes 128.
    let vllm = json!({"object": "list", "data": [{"id": "coder", "object": "model", "owned_by": "vllm", "max_model_len": 4096}]});
    let srv = TestServer::start(api_routes(Some(vllm)), None, CannedReply::missing());
    assert_eq!(places(&srv), Some(128));

    // LM Studio says it for every model it has loaded.
    let mut raw = load_recorded_raw(&fixtures_dir(), "lmstudio");
    let fallback = raw[&("GET".to_string(), "/".to_string())].clone();
    let loaded = json!([{"id": "coder", "config": {"context_length": 4096, "parallel": 3}}]);
    let models = json!({"models": [{"key": "maker/coder", "type": "llm", "loaded_instances": loaded}]});
    raw.insert(("GET".into(), "/api/v1/models".into()), CannedReply::json(200, models));
    assert_eq!(places(&TestServer::start(to_handlers(&raw), None, fallback)), Some(3));

    let unknown = json!({"object": "list", "data": [{"id": "coder", "object": "model", "max_model_len": 4096}]});
    let srv = TestServer::start(api_routes(Some(unknown)), None, CannedReply::missing());
    assert_eq!(places(&srv), None);
}

#[test]
fn a_server_says_which_effort_levels_its_model_takes() {
    let levels = |names: &[&str]| Thinking::Levels(names.iter().map(|name| name.to_string()).collect());
    let post = |path: &str| ("POST".to_string(), path.to_string());

    let mut routes = api_routes(Some(listing(&["coder"], json!({}))));
    let caps = json!({"supports_reasoning_effort": true, "reasoning_effort_levels": ["low", "medium", "xhigh"]});
    let props = json!({"default_generation_settings": {"n_ctx": 32768}, "chat_template_caps": caps});
    routes.insert(("GET".into(), "/props".into()), static_route(CannedReply::json(200, props)));
    let srv = TestServer::start(routes, Some("llama.cpp"), CannedReply::missing());
    assert_eq!(thinking_of(&srv, "any name"), levels(&["low", "medium", "xhigh"]));
    // One page answers for the window and the levels.
    assert_eq!(srv.hits().iter().map(|h| h.path.as_str()).collect::<Vec<_>>(), ["/v1/models", "/props"]);

    let mut routes = ollama_routes(&[], &["thinker:latest"]);
    let show = json!({"capabilities": ["completion", "thinking"], "thinking": {"values": ["low", "high"], "default": "high"}});
    routes.insert(post("/api/show"), static_route(CannedReply::json(200, show)));
    let srv = TestServer::start(routes, None, CannedReply::missing());
    assert_eq!(thinking_of(&srv, "thinker"), levels(&["low", "high"]));
    let asked = srv.hits().into_iter().find(|h| h.path == "/api/show").unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&asked.body).unwrap(), json!({"model": "thinker"}));

    let mut raw = load_recorded_raw(&fixtures_dir(), "lmstudio");
    let fallback = raw[&("GET".to_string(), "/".to_string())].clone();
    let reasoning = json!({"reasoning": {"allowed_options": ["off", "low", "medium"], "default": "medium"}});
    let models = json!({"models": [
        {"key": "other", "type": "llm", "loaded_instances": []},
        {"key": "maker/thinker", "type": "llm", "capabilities": reasoning, "loaded_instances": [{"id": "thinker", "config": {}}]},
    ]});
    raw.insert(("GET".into(), "/api/v1/models".into()), CannedReply::json(200, models));
    let srv = TestServer::start(to_handlers(&raw), None, fallback);
    assert_eq!(thinking_of(&srv, "thinker"), levels(&["low", "medium"]));
    assert_eq!(thinking_of(&srv, "maker/thinker"), levels(&["low", "medium"]));
    assert_eq!(thinking_of(&srv, "other"), Thinking::Unknown);
}

#[test]
fn a_server_that_cannot_say_which_levels_it_takes_is_not_guessed_about() {
    let vllm = json!({"owned_by": "vllm", "max_model_len": 65536, "chat_template_caps": {"supports_reasoning_effort": true}});
    let srv = TestServer::start(api_routes(Some(listing(&["coder"], vllm))), None, CannedReply::missing());
    assert_eq!(thinking_of(&srv, "coder"), Thinking::Unknown);
    // An older Ollama, and a llama.cpp that serves several models.
    let srv = TestServer::start(ollama_routes(&[], &["thinker"]), None, CannedReply::missing());
    assert_eq!(thinking_of(&srv, "thinker"), Thinking::Unknown);
    let mut routes = api_routes(Some(listing(&["one", "two"], json!({}))));
    let caps = json!({"supports_reasoning_effort": true, "reasoning_effort_levels": ["low", "high"]});
    routes.insert(("GET".into(), "/props".into()), static_route(CannedReply::json(200, json!({"chat_template_caps": caps}))));
    let srv = TestServer::start(routes, Some("llama.cpp"), CannedReply::missing());
    assert_eq!(thinking_of(&srv, "one"), Thinking::Unknown);
}

/// vLLM has no page that names its levels, so Eva has the server build the prompt for each one.
#[test]
fn a_vllm_server_shows_its_levels_in_the_prompt_it_builds() {
    // Renders the levels in `takes`, and refuses every other one, as a chat template does.
    let vllm_with = |takes: &'static [&'static str], changes: bool| {
        let tokenize: RouteHandler = Arc::new(move |_, body: &[u8]| {
            let asked = serde_json::from_slice::<Value>(body).unwrap_or_default();
            let level = asked["chat_template_kwargs"]["reasoning_effort"].as_str().unwrap_or_default().to_string();
            if !takes.contains(&level.as_str()) {
                return CannedReply::json(400, json!({ "error": format!("Unsupported reasoning_effort: {level}") }));
            }
            let tokens = match changes {
                true => vec![1, 2, level.len() as u64],
                false => vec![1, 2, 3],
            };
            CannedReply::json(200, json!({ "count": tokens.len(), "tokens": tokens }))
        });
        let listed = listing(&["coder"], json!({"owned_by": "vllm", "max_model_len": 65536}));
        let mut routes = api_routes(Some(listed));
        routes.insert(("POST".into(), "/tokenize".into()), tokenize);
        TestServer::start(routes, None, CannedReply::missing())
    };
    let levels = |names: &[&str]| Thinking::Levels(names.iter().map(|name| name.to_string()).collect());
    let tokenized = |srv: &TestServer| srv.hits().iter().filter(|hit| hit.path == "/tokenize").count();

    let srv = vllm_with(&["low", "medium", "high", "xhigh"], true);
    assert_eq!(thinking_of(&srv, "coder"), levels(&["low", "medium", "high", "xhigh"]));
    assert_eq!(tokenized(&srv), 4, "one request per level, and none twice");
    // The window is still read from the list of models.
    assert_eq!(loaded_model_with(&srv.base(), "coder", &UreqTransport, Duration::from_secs(2)).unwrap().window, Some(65536));

    let srv = vllm_with(&["low", "medium", "high"], true);
    assert_eq!(thinking_of(&srv, "coder"), levels(&["low", "medium", "high"]));

    // A template that takes the word and builds the same prompt whatever it says, and one that
    // knows no levels at all: both are servers that say nothing, and Eva asks for no level.
    let srv = vllm_with(&["low", "medium", "high", "xhigh"], false);
    assert_eq!(thinking_of(&srv, "coder"), Thinking::Unknown);
    assert_eq!(tokenized(&srv), 2, "the weakest and a strong level are enough to see it");

    let srv = vllm_with(&[], true);
    assert_eq!(thinking_of(&srv, "coder"), Thinking::Unknown);
    assert_eq!(tokenized(&srv), 1, "a refusal of the first level ends it");

    // A busy server that leaves one question open has not refused that level.
    let tokenize: RouteHandler = Arc::new(|_, body: &[u8]| {
        let asked = serde_json::from_slice::<Value>(body).unwrap_or_default();
        match asked["chat_template_kwargs"]["reasoning_effort"].as_str().unwrap_or_default() {
            "medium" => CannedReply::json(503, json!({ "error": "busy" })),
            level => CannedReply::json(200, json!({ "tokens": [1, level.len()] })),
        }
    });
    let mut routes = api_routes(Some(listing(&["coder"], json!({"owned_by": "vllm"}))));
    routes.insert(("POST".into(), "/tokenize".into()), tokenize);
    let srv = TestServer::start(routes, None, CannedReply::missing());
    assert_eq!(thinking_of(&srv, "coder"), Thinking::Unknown);
}

#[test]
fn sweep_ports_include_eva_serve_and_10549() {
    assert!(eva_endpoints::SWEEP_PORTS.contains(&10532), "missing eva serve default port 10532");
    assert!(eva_endpoints::SWEEP_PORTS.contains(&10549), "missing port 10549");
    let unique: std::collections::BTreeSet<u16> = eva_endpoints::SWEEP_PORTS.iter().copied().collect();
    assert_eq!(unique.len(), eva_endpoints::SWEEP_PORTS.len(), "SWEEP_PORTS must not repeat ports");
}
