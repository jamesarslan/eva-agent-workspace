//! Core endpoint probing, server classification, protocol detection, context lookup, and loopback scan.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::address::{auth_headers, normalise_address, parse_url, root_of, EndpointError};
use crate::describe::{describe, DescribedEndpoint};
use crate::http::{HttpResponse, Transport, UreqTransport};
use crate::kinds::{
    find_kind, hint_text, ContextSource, IdentityMatch, HINT_LMSTUDIO_SERVER_OFF, IDENTITY_RULES,
    KINDS, LMSTUDIO_CONTROL_PORTS, SWEEP_PORTS,
};

/// Timeout per request during loopback port sweep.
pub const SWEEP_TIMEOUT: Duration = Duration::from_secs(1);
/// Timeout per request when probing a typed address or protocols.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Default timeout for live `model_context` lookups.
pub const MODEL_CONTEXT_TIMEOUT: Duration = Duration::from_millis(1500);
/// Timeout for `late_system` chat-template checks.
pub const LATE_TIMEOUT: Duration = Duration::from_secs(20);
/// TCP connect timeout used to filter closed loopback ports during sweep.
pub const LISTEN_TIMEOUT: Duration = Duration::from_millis(250);

const MAX_MODELS: usize = 500;
const SWEEP_WORKERS: usize = 8;

const LATE_TURNS: &[(&str, &str)] = &[
    ("user", "Hi."),
    ("assistant", "Hello."),
    ("system", "Answer in one word."),
    ("user", "Say OK."),
];

/// Authentication status observed when probing an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthState {
    None,
    Required,
    Accepted,
    Rejected,
}

/// Chat protocol support detected on an endpoint (`None` means unknown/unconfirmed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protocols {
    pub chat: Option<bool>,
    pub responses: Option<bool>,
    pub messages: Option<bool>,
}

/// One model reported by a server during probing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub context: Option<u64>,
    pub loaded: Option<bool>,
}

/// Simplified model entry returned by [`listed`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedModel {
    pub id: String,
    pub context: Option<u64>,
}

/// Raw probe result for one endpoint before `describe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointRecord {
    pub base: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    pub kind: String,
    pub auth: AuthState,
    pub models: Vec<ModelInfo>,
    pub protocols: Protocols,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub late_system: Option<bool>,
}

/// User-facing hint returned by [`scan`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hint {
    pub id: String,
    pub text: String,
}

/// Raw result of [`sweep_with`] before `describe`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SweepResult {
    pub v: u8,
    pub endpoints: Vec<EndpointRecord>,
    pub hints: Vec<String>,
}

/// Result of [`scan`] / [`scan_with`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanResult {
    pub endpoints: Vec<DescribedEndpoint>,
    pub hints: Vec<Hint>,
}

/// Safely parse JSON bytes into a `serde_json::Value` (bounded recursion).
pub fn parse_json(body: &[u8]) -> Option<Value> {
    serde_json::from_slice(body).ok()
}

fn dig<'a>(doc: Option<&'a Value>, path: &[&str]) -> Option<&'a Value> {
    let mut cur = doc?;
    for key in path {
        cur = cur.as_object()?.get(*key)?;
    }
    Some(cur)
}

fn item_id(item: &Value) -> Option<&str> {
    let obj = item.as_object()?;
    let val = if obj.contains_key("id") {
        obj.get("id")
    } else {
        obj.get("name")
    };
    val.and_then(Value::as_str)
}

fn extract_items(doc: &Value) -> Option<Vec<&Value>> {
    let rows = match doc {
        Value::Object(map) => {
            let candidate = if map.contains_key("data") {
                map.get("data")
            } else {
                map.get("models")
            };
            match candidate {
                Some(Value::Array(arr)) => Some(arr),
                None | Some(Value::Null)
                    if map.get("object").and_then(Value::as_str) == Some("list") =>
                {
                    return Some(Vec::new());
                }
                _ => None,
            }
        }
        Value::Array(arr) => Some(arr),
        _ => None,
    }?;

    Some(rows.iter().filter(|r| item_id(r).is_some()).collect())
}

fn extract_window(item: &Value) -> Option<u64> {
    let obj = item.as_object()?;
    for key in [
        "context_length",
        "context_window",
        "max_model_len",
        "max_input_tokens",
    ] {
        if let Some(val) = obj.get(key) {
            if let Some(n) = val.as_u64() {
                if n > 0 {
                    return Some(n);
                }
            }
        }
    }
    None
}

/// Extract model IDs and reported context windows from a `/models` JSON payload.
pub fn listed(payload: &Value) -> Option<Vec<ListedModel>> {
    let items = extract_items(payload)?;
    Some(
        items
            .into_iter()
            .filter_map(|item| {
                let id = item_id(item)?;
                Some(ListedModel {
                    id: id.to_string(),
                    context: extract_window(item),
                })
            })
            .collect(),
    )
}

fn identify(
    root: &str,
    head: &BTreeMap<String, String>,
    items: Option<&[&Value]>,
    transport: &dyn Transport,
    timeout: Duration,
) -> Option<&'static str> {
    let server = head
        .get("server")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let realm = head
        .get("www-authenticate")
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let owners: HashSet<String> = items
        .unwrap_or(&[])
        .iter()
        .filter_map(|i| i.as_object()?.get("owned_by"))
        .map(|v| match v {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        })
        .collect();

    for kind in KINDS {
        let marks = kind.identity;
        if marks.server.iter().any(|s| server.contains(s))
            || marks.owned_by.iter().any(|o| owners.contains(*o))
            || marks.realm.iter().any(|r| realm.contains(r))
        {
            return Some(kind.id);
        }
    }

    let empty_headers = BTreeMap::new();
    let mut seen: HashMap<&'static str, HttpResponse> = HashMap::new();
    for rule in IDENTITY_RULES {
        let resp = seen
            .entry(rule.path)
            .or_insert_with(|| {
                let url = format!("{root}{}", rule.path);
                transport.request("GET", &url, &empty_headers, None, timeout)
            });
        if resp.status != 200 {
            continue;
        }
        let doc = parse_json(&resp.body);
        let text = String::from_utf8_lossy(&resp.body);
        let matched = match rule.matcher {
            IdentityMatch::EqStr(keys, want) => {
                dig(doc.as_ref(), keys).and_then(Value::as_str) == Some(want)
            }
            IdentityMatch::EqBool(keys, want) => {
                dig(doc.as_ref(), keys).and_then(Value::as_bool) == Some(want)
            }
            IdentityMatch::Has(keys) => doc
                .as_ref()
                .and_then(Value::as_object)
                .is_some_and(|obj| keys.iter().all(|k| obj.contains_key(*k))),
            IdentityMatch::Text(want) => text.contains(want),
            IdentityMatch::TextIs(want) => text.trim() == want,
            IdentityMatch::Server(want) => resp.header("server").to_ascii_lowercase().contains(want),
        };
        if matched {
            return Some(rule.kind);
        }
    }

    let items = items?;
    let health = seen
        .get("/health")
        .and_then(|r| parse_json(&r.body));
    let plain = !items.is_empty()
        && !items
            .iter()
            .any(|i| i.as_object().is_some_and(|m| m.contains_key("owned_by")));
    if plain
        && health
            .as_ref()
            .and_then(|h| h.as_object())
            .and_then(|m| m.get("status"))
            .and_then(Value::as_str)
            == Some("ok")
    {
        return Some("mlx-lm");
    }

    Some("generic")
}

fn collect_models(
    root: &str,
    kind_id: &str,
    items: &[&Value],
    transport: &dyn Transport,
    headers: &BTreeMap<String, String>,
    timeout: Duration,
) -> Vec<ModelInfo> {
    let plan = find_kind(kind_id)
        .map(|k| k.context_source)
        .unwrap_or(ContextSource::Item);

    let mut sizes: HashMap<String, Option<u64>> = HashMap::new();
    let mut loaded: Option<HashSet<String>> = None;
    let mut skip: HashSet<String> = HashSet::new();
    let mut shared: Option<u64> = None;

    match plan {
        ContextSource::Ollama => {
            let url = format!("{root}/api/ps");
            let resp = transport.request("GET", &url, headers, None, timeout);
            if let Some(rows) = parse_json(&resp.body)
                .as_ref()
                .and_then(|d| d.as_object())
                .and_then(|m| m.get("models"))
                .and_then(Value::as_array)
            {
                let mut set = HashSet::new();
                for row in rows {
                    if let Some(obj) = row.as_object() {
                        let win = extract_window(row);
                        for field in ["name", "model"] {
                            if let Some(key) = obj.get(field).and_then(Value::as_str) {
                                set.insert(key.to_string());
                                sizes.insert(key.to_string(), win);
                            }
                        }
                    }
                }
                loaded = Some(set);
            }
        }
        ContextSource::LmStudio => {
            let url = format!("{root}/api/v1/models");
            let resp = transport.request("GET", &url, headers, None, timeout);
            if let Some(rows) = parse_json(&resp.body)
                .as_ref()
                .and_then(|d| d.as_object())
                .and_then(|m| m.get("models"))
                .and_then(Value::as_array)
            {
                let mut set = HashSet::new();
                for row in rows {
                    let Some(obj) = row.as_object() else {
                        continue;
                    };
                    let name = obj.get("key").and_then(Value::as_str);
                    let embeds = matches!(
                        obj.get("type").and_then(Value::as_str),
                        Some("embedding" | "embeddings")
                    );
                    if embeds {
                        if let Some(n) = name {
                            skip.insert(n.to_string());
                        }
                    }
                    if let Some(running) = obj.get("loaded_instances").and_then(Value::as_array) {
                        for inst in running {
                            if let Some(inst_obj) = inst.as_object() {
                                let size = inst_obj.get("config").and_then(extract_window);
                                let inst_id = inst_obj.get("id").and_then(Value::as_str);
                                for key in [name, inst_id].into_iter().flatten() {
                                    set.insert(key.to_string());
                                    sizes.insert(key.to_string(), size);
                                }
                            }
                        }
                    }
                }
                loaded = Some(set);
            }
        }
        ContextSource::Props if items.len() == 1 => {
            let url = format!("{root}/props");
            let resp = transport.request("GET", &url, headers, None, timeout);
            let doc = parse_json(&resp.body);
            shared = dig(doc.as_ref(), &["default_generation_settings", "n_ctx"])
                .and_then(Value::as_u64)
                .filter(|&n| n > 0);
            let set: HashSet<String> = items
                .iter()
                .filter_map(|i| item_id(i).map(String::from))
                .collect();
            loaded = Some(set);
        }
        ContextSource::Kobold => {
            let url = format!("{root}/api/extra/true_max_context_length");
            let resp = transport.request("GET", &url, headers, None, timeout);
            let doc = parse_json(&resp.body);
            shared = dig(doc.as_ref(), &["value"])
                .and_then(Value::as_u64)
                .filter(|&n| n > 0);
        }
        _ => {}
    }

    let mut out = Vec::new();
    for item in items {
        let Some(ident) = item_id(item) else {
            continue;
        };
        if skip.contains(ident) {
            continue;
        }
        let mut size = sizes.get(ident).copied().flatten().or(shared);
        if size.is_none() && plan == ContextSource::Item {
            size = extract_window(item);
        }
        let state = loaded.as_ref().map(|set| set.contains(ident));
        out.push(ModelInfo {
            id: ident.to_string(),
            context: size,
            loaded: state,
        });
        if out.len() >= MAX_MODELS {
            break;
        }
    }
    out
}

fn classify_protocol(code: u16, body: &[u8]) -> Option<bool> {
    let text = String::from_utf8_lossy(body).to_ascii_lowercase();
    if matches!(code, 405 | 501)
        || (code == 404 && !text.contains("model"))
        || (code == 200 && text.contains("unexpected endpoint"))
    {
        Some(false)
    } else if matches!(code, 200 | 400 | 422) {
        Some(true)
    } else {
        None
    }
}

/// Probe `chat`, `responses`, and `messages` routes on `base` with an optional Anthropic path prefix.
pub fn probe_protocols_raw(
    base: &str,
    prefix: &str,
    transport: &dyn Transport,
    headers: &BTreeMap<String, String>,
    timeout: Duration,
) -> Protocols {
    let stem = base.strip_suffix("/v1").unwrap_or(base);
    let mut sent = headers.clone();
    sent.insert("Content-Type".to_string(), "application/json".to_string());

    let chat_url = format!("{base}/chat/completions");
    let responses_url = format!("{base}/responses");
    let messages_url = format!("{stem}{prefix}/v1/messages");

    let chat_resp = transport.request("POST", &chat_url, &sent, Some(b"{}"), timeout);
    let responses_resp = transport.request("POST", &responses_url, &sent, Some(b"{}"), timeout);
    let messages_resp = transport.request("POST", &messages_url, &sent, Some(b"{}"), timeout);

    Protocols {
        chat: classify_protocol(chat_resp.status, &chat_resp.body),
        responses: classify_protocol(responses_resp.status, &responses_resp.body),
        messages: classify_protocol(messages_resp.status, &messages_resp.body),
    }
}

/// Probe the three chat protocols on `base` with an optional API key using the default transport.
pub fn probe_protocols(base: &str, key: &str) -> Result<Protocols, EndpointError> {
    probe_protocols_with(base, key, &UreqTransport, PROBE_TIMEOUT)
}

/// Probe the three chat protocols on `base` using an injected transport and timeout.
pub fn probe_protocols_with(
    base: &str,
    key: &str,
    transport: &dyn Transport,
    timeout: Duration,
) -> Result<Protocols, EndpointError> {
    let headers = auth_headers(key)?;
    Ok(probe_protocols_raw(base, "", transport, &headers, timeout))
}

fn late_answer(code: u16, body: &[u8]) -> Option<bool> {
    if (200..300).contains(&code) {
        return Some(true);
    }
    if code >= 400 {
        let text = String::from_utf8_lossy(body).to_ascii_lowercase();
        if text.contains("system") || text.contains("developer") {
            return Some(false);
        }
    }
    None
}

/// Check whether the server accepts a system/developer message after the first turn.
///
/// Returns `Some(true)` or `Some(false)` when the server answered, `None` when it could not be determined.
pub fn late_system(
    base: &str,
    model: &str,
    headers: &BTreeMap<String, String>,
    protocols: Protocols,
) -> Option<bool> {
    late_system_with(base, model, headers, protocols, &UreqTransport, LATE_TIMEOUT)
}

/// Check late system/developer message handling with an injected transport and timeout.
pub fn late_system_with(
    base: &str,
    model: &str,
    headers: &BTreeMap<String, String>,
    protocols: Protocols,
    transport: &dyn Transport,
    timeout: Duration,
) -> Option<bool> {
    let mut sent = headers.clone();
    sent.insert("Content-Type".to_string(), "application/json".to_string());

    let mut asks: Vec<(String, Value)> = Vec::new();
    if protocols.chat != Some(false) {
        let messages: Vec<Value> = LATE_TURNS
            .iter()
            .map(|(role, content)| json!({ "role": role, "content": content }))
            .collect();
        asks.push((
            format!("{base}/chat/completions"),
            json!({
                "model": model,
                "messages": messages,
                "max_tokens": 1,
                "stream": false,
            }),
        ));
    }
    if protocols.responses == Some(true) {
        let input: Vec<Value> = LATE_TURNS
            .iter()
            .map(|(role, content)| {
                let mapped = if *role == "system" { "developer" } else { *role };
                json!({ "type": "message", "role": mapped, "content": content })
            })
            .collect();
        asks.push((
            format!("{base}/responses"),
            json!({
                "model": model,
                "input": input,
                "max_output_tokens": 16,
                "stream": false,
            }),
        ));
    }

    let mut any_true = false;
    for (url, doc) in asks {
        let Ok(payload) = serde_json::to_vec(&doc) else {
            continue;
        };
        let resp = transport.request("POST", &url, &sent, Some(&payload), timeout);
        match late_answer(resp.status, &resp.body) {
            Some(false) => return Some(false),
            Some(true) => any_true = true,
            None => {}
        }
    }

    if any_true {
        Some(true)
    } else {
        None
    }
}

/// Probe one normalized base URL (e.g. `http://127.0.0.1:11434/v1`) and classify it.
pub fn probe_base(
    base: &str,
    transport: &dyn Transport,
    headers: &BTreeMap<String, String>,
    timeout: Duration,
) -> Option<EndpointRecord> {
    let root = root_of(base);
    let models_url = format!("{base}/models");
    let resp = transport.request("GET", &models_url, headers, None, timeout);
    if resp.status == 0 || resp.header("server").to_ascii_lowercase().contains("airtunes") {
        return None;
    }

    let doc = if resp.status == 200 {
        parse_json(&resp.body)
    } else {
        None
    };
    let items = doc.as_ref().and_then(extract_items);
    let locked = matches!(resp.status, 401 | 403);
    if items.is_none() && !locked {
        return None;
    }

    let kind = identify(&root, &resp.headers, items.as_deref(), transport, timeout)
        .unwrap_or("generic");

    if locked {
        return Some(EndpointRecord {
            base: base.to_string(),
            port: None,
            kind: kind.to_string(),
            auth: if headers.is_empty() {
                AuthState::Required
            } else {
                AuthState::Rejected
            },
            models: Vec::new(),
            protocols: Protocols::default(),
            late_system: None,
        });
    }

    let auth = if headers.is_empty() {
        AuthState::None
    } else {
        AuthState::Accepted
    };
    let items_slice = items.as_deref().unwrap_or(&[]);
    let models = collect_models(&root, kind, items_slice, transport, headers, timeout);
    let prefix = find_kind(kind).map(|k| k.anthropic_prefix).unwrap_or("");
    let protocols = probe_protocols_raw(base, prefix, transport, headers, timeout);

    Some(EndpointRecord {
        base: base.to_string(),
        port: None,
        kind: kind.to_string(),
        auth,
        models,
        protocols,
        late_system: None,
    })
}

/// Probe a user-typed server address using the default transport.
pub fn probe(address: &str, key: &str) -> Result<DescribedEndpoint, EndpointError> {
    probe_with(address, key, &UreqTransport, PROBE_TIMEOUT)
}

/// Probe a user-typed server address using an injected transport and timeout.
pub fn probe_with(
    address: &str,
    key: &str,
    transport: &dyn Transport,
    timeout: Duration,
) -> Result<DescribedEndpoint, EndpointError> {
    let base = normalise_address(address)?;
    let headers = auth_headers(key)?;

    let parsed = parse_url(&base).ok_or_else(|| {
        EndpointError::new(
            "Use a plain API address such as http://127.0.0.1:1234/v1, with no user name, password, query string or special characters.",
        )
    })?;
    let path = parsed.path.as_str();
    let candidates: Vec<String> = if path.is_empty() {
        vec![format!("{base}/v1"), base.clone()]
    } else if path.ends_with("/v1") {
        vec![base.clone()]
    } else {
        vec![base.clone(), format!("{base}/v1")]
    };

    struct CountingTransport<'a> {
        inner: &'a dyn Transport,
        any_answered: Mutex<bool>,
    }

    impl Transport for CountingTransport<'_> {
        fn request(
            &self,
            method: &str,
            url: &str,
            headers: &BTreeMap<String, String>,
            body: Option<&[u8]>,
            timeout: Duration,
        ) -> HttpResponse {
            let reply = self.inner.request(method, url, headers, body, timeout);
            if reply.status != 0 {
                if let Ok(mut flag) = self.any_answered.lock() {
                    *flag = true;
                }
            }
            reply
        }

        fn is_listening(&self, port: u16, timeout: Duration) -> bool {
            self.inner.is_listening(port, timeout)
        }
    }

    let tracker = CountingTransport {
        inner: transport,
        any_answered: Mutex::new(false),
    };

    for candidate in &candidates {
        if let Some(record) = probe_base(candidate, &tracker, &headers, timeout) {
            return Ok(describe(&record, ""));
        }
        let answered = tracker.any_answered.lock().map(|g| *g).unwrap_or(false);
        if !answered {
            break;
        }
    }

    let origin = parsed.origin();
    let answered = tracker.any_answered.lock().map(|g| *g).unwrap_or(false);
    if !answered {
        Err(EndpointError::new(format!(
            "Nothing answered at {origin}. Start the server or check the address and port, then try again."
        )))
    } else {
        Err(EndpointError::new(format!(
            "{origin} answered, but not as an OpenAI-compatible API. Check the address; most servers use a path that ends in /v1."
        )))
    }
}

/// Sweep the given loopback ports and LM Studio control ports using `transport`.
pub fn sweep_with(
    ports: &[u16],
    control_ports: &[u16],
    transport: &dyn Transport,
    timeout: Duration,
) -> SweepResult {
    let empty_headers = BTreeMap::new();
    let results: Vec<Mutex<Option<EndpointRecord>>> =
        (0..ports.len()).map(|_| Mutex::new(None)).collect();
    let next_idx = AtomicUsize::new(0);
    let worker_count = SWEEP_WORKERS.min(ports.len().max(1));

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| loop {
                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                if idx >= ports.len() {
                    break;
                }
                let port = ports[idx];
                if !transport.is_listening(port, LISTEN_TIMEOUT) {
                    continue;
                }
                let base = format!("http://127.0.0.1:{port}/v1");
                if let Some(mut record) = probe_base(&base, transport, &empty_headers, timeout) {
                    if record.kind != "generic" || record.auth == AuthState::None {
                        record.port = Some(port);
                        if let Ok(mut slot) = results[idx].lock() {
                            *slot = Some(record);
                        }
                    }
                }
            });
        }
    });

    let found: Vec<EndpointRecord> = results
        .into_iter()
        .filter_map(|m| m.into_inner().ok().flatten())
        .collect();

    let mut hints = Vec::new();
    if !found.iter().any(|r| r.kind == "lmstudio") {
        for &port in control_ports {
            if !transport.is_listening(port, LISTEN_TIMEOUT) {
                continue;
            }
            let greeting = format!("http://127.0.0.1:{port}/lmstudio-greeting");
            let resp = transport.request("GET", &greeting, &empty_headers, None, timeout);
            let doc = parse_json(&resp.body);
            if dig(doc.as_ref(), &["lmstudio"]).and_then(Value::as_bool) == Some(true) {
                hints.push(HINT_LMSTUDIO_SERVER_OFF.to_string());
                break;
            }
        }
    }

    SweepResult {
        v: 1,
        endpoints: found,
        hints,
    }
}

/// Sweep standard loopback ports for running model servers, optionally skipping one port.
pub fn scan(skip_port: Option<u16>) -> ScanResult {
    let ports: Vec<u16> = SWEEP_PORTS
        .iter()
        .copied()
        .filter(|&p| Some(p) != skip_port)
        .collect();
    scan_with(&ports, LMSTUDIO_CONTROL_PORTS, &UreqTransport, SWEEP_TIMEOUT)
}

/// Sweep custom loopback ports and control ports using an injected transport and timeout.
pub fn scan_with(
    ports: &[u16],
    control_ports: &[u16],
    transport: &dyn Transport,
    timeout: Duration,
) -> ScanResult {
    let raw = sweep_with(ports, control_ports, transport, timeout);
    let endpoints = raw.endpoints.iter().map(|r| describe(r, "")).collect();
    let hints = raw
        .hints
        .into_iter()
        .filter_map(|id| {
            let text = hint_text(&id)?;
            Some(Hint {
                id,
                text: text.to_string(),
            })
        })
        .collect();
    ScanResult { endpoints, hints }
}

/// Live lookup of the context window reported by a server for a specific model.
pub fn model_context(base: &str, kind: &str, model: &str, token: &str) -> Option<u64> {
    model_context_with(base, kind, model, token, &UreqTransport, MODEL_CONTEXT_TIMEOUT)
}

/// Live lookup of a model's context window using an injected transport and timeout.
pub fn model_context_with(
    base: &str,
    kind: &str,
    model: &str,
    token: &str,
    transport: &dyn Transport,
    timeout: Duration,
) -> Option<u64> {
    find_kind(kind)?;
    let headers = auth_headers(token).ok()?;
    let models_url = format!("{base}/models");
    let resp = transport.request("GET", &models_url, &headers, None, timeout);
    if resp.status != 200 {
        return None;
    }
    let doc = parse_json(&resp.body)?;
    let items = extract_items(&doc)?;
    let root = root_of(base);
    let rows = collect_models(&root, kind, &items, transport, &headers, timeout);
    rows.into_iter()
        .find(|m| m.id == model)
        .and_then(|m| m.context)
}
