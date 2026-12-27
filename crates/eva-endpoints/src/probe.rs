//! Core endpoint probing, server classification, protocol detection, context lookup, and loopback scan.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::address::{auth_headers, is_loopback, normalise_address, parse_url, root_of, EndpointError};
use crate::describe::{describe, DescribedEndpoint};
use crate::facts::{has_own_interface, list_request};
use crate::http::{HttpResponse, Transport, UreqTransport};
use crate::kinds::{
    find_kind, hint_text, ContextSource, IdentityMatch, HINT_LMSTUDIO_SERVER_OFF, IDENTITY_RULES,
    KINDS, LMSTUDIO_CONTROL_PORTS, SWEEP_PORTS,
};
use crate::thinking::Thinking;
use crate::tool_calls::{tool_trouble, ToolTrouble};

/// Timeout per request during loopback port sweep.
pub const SWEEP_TIMEOUT: Duration = Duration::from_secs(1);
/// Timeout per request when probing a typed address or protocols.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// Default timeout for live `model_context` lookups.
pub const MODEL_CONTEXT_TIMEOUT: Duration = Duration::from_millis(1500);
/// Limit for all requests of one [`loaded_model`] lookup together. A turn waits for it.
const LOADED_MODEL_TIMEOUT: Duration = Duration::from_secs(2);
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

pub(crate) fn extract_items(doc: &Value) -> Option<Vec<&Value>> {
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

pub(crate) fn identify(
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

/// What Anthropic or OpenAI answers to `key`. One request for the list of models says it.
fn probe_service(base: &str, key: &str, transport: &dyn Transport, timeout: Duration) -> Option<DescribedEndpoint> {
    let (url, headers) = list_request(base, key.trim());
    let resp = transport.request("GET", &url, &headers, None, timeout);
    let doc = Some(&resp).filter(|resp| resp.status == 200).and_then(|resp| parse_json(&resp.body));
    let items = doc.as_ref().and_then(extract_items).unwrap_or_default();
    let ids = items.iter().filter_map(|item| item["id"].as_str());
    let record = EndpointRecord {
        base: base.to_string(),
        port: None,
        kind: "generic".to_string(),
        auth: match resp.status {
            0 => return None,
            401 | 403 if key.trim().is_empty() => AuthState::Required,
            401 | 403 => AuthState::Rejected,
            _ => AuthState::Accepted,
        },
        models: ids.map(|id| ModelInfo { id: id.to_string(), context: None, loaded: None }).collect(),
        protocols: Protocols { chat: Some(true), ..Protocols::default() },
        late_system: None,
    };
    Some(describe(&record, ""))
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
    if has_own_interface(&base) {
        return probe_service(&base, key, transport, timeout)
            .ok_or_else(|| EndpointError::new(format!("{} does not answer. Check the internet connection, then try again.", parsed.origin())));
    }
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

/// How many tokens the server at `address` on this computer, which needs `key`, has loaded for
/// `model`.
///
/// The key goes where the messages take it already, to this one server, and only to its list of
/// models and to the page that also says whether it sees pictures. Nobody else is looked for with it.
pub fn loaded_window_with_key(address: &str, key: &str, model: &str, transport: &dyn Transport) -> Option<u64> {
    let root = own_root(address)?;
    let headers = BTreeMap::from([("Authorization".to_string(), format!("Bearer {}", key.trim()))]);
    let transport = Until::new(transport, LOADED_MODEL_TIMEOUT);
    let ask = |page: &str| {
        let resp = transport.request("GET", &format!("{root}{page}"), &headers, None, LOADED_MODEL_TIMEOUT);
        parse_json(&resp.body).filter(|_| resp.status == 200)
    };
    let list = ask("/v1/models")?;
    let of_model = extract_items(&list)?.into_iter().find(|item| item_id(item).is_some_and(|id| same_model(id, model)));
    // A list can also name what a model was trained with. This field is what the server was started with.
    let window = match of_model.and_then(|item| item.get("max_model_len")?.as_u64()) {
        Some(window) => window,
        None => dig(ask("/props").as_ref(), &["default_generation_settings", "n_ctx"])?.as_u64()?,
    };
    (window > 0).then_some(window)
}

/// What a server on this computer says about a model without being sent a prompt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadedModel {
    /// How many tokens it has loaded for the model, or `None` when it does not say.
    pub window: Option<u64>,
    pub thinking: Thinking,
    /// How many requests it works at the same time, or `None` when it does not say.
    pub places: Option<usize>,
    /// Why the tools of the model will not work, or `None` when it says nothing about that.
    pub trouble: Option<ToolTrouble>,
}

/// vLLM does not say how many conversations it works at the same time. It takes this many unless
/// it is started with another `--max-num-seqs`, and lets the others wait by itself.
const VLLM_PLACES: usize = 128;

/// What the server at `address` says about `model` now, or `None` when it does not answer.
///
/// Only asks a server on this computer, without a key and without sending a prompt.
pub fn loaded_model(address: &str, model: &str) -> Option<LoadedModel> {
    loaded_model_with(address, model, &UreqTransport, LOADED_MODEL_TIMEOUT)
}

/// [`loaded_model`] using an injected transport and a limit for all requests together.
pub fn loaded_model_with(
    address: &str,
    model: &str,
    transport: &dyn Transport,
    limit: Duration,
) -> Option<LoadedModel> {
    let (root, no_key) = (own_root(address)?, BTreeMap::new());
    let transport = &Until::new(transport, limit);
    let resp = transport.request("GET", &format!("{root}/v1/models"), &no_key, None, limit);
    if resp.status != 200 {
        return None;
    }
    let doc = parse_json(&resp.body)?;
    let items = extract_items(&doc)?;
    let kind = identify(&root, &resp.headers, Some(&items), transport, limit)?;
    // An unknown server may name the most the model could ever hold, and any server can have a
    // version or say that its health is OK. Of these only this field is what it was started with.
    if matches!(kind, "generic" | "vllm" | "llama-swap") {
        let window = items
            .iter()
            .find(|item| item_id(item).is_some_and(|id| same_model(id, model)))
            .and_then(|item| item.get("max_model_len"))
            .and_then(Value::as_u64)
            .filter(|&n| n > 0);
        let thinking = match kind {
            "vllm" => rendered_levels(&root, model, transport, limit),
            _ => Thinking::Unknown,
        };
        return Some(LoadedModel { window, thinking, places: (kind == "vllm").then_some(VLLM_PLACES), trouble: None });
    }
    let rows = collect_models(&root, kind, &items, transport, &no_key, limit);
    let source = find_kind(kind)?.context_source;
    // These answer every request with the one model they hold, whatever name it is given.
    let holds_one = rows.len() == 1 && matches!(source, ContextSource::Props | ContextSource::Kobold);
    let window = rows
        .into_iter()
        .find(|m| holds_one || same_model(&m.id, model))
        .and_then(|m| m.context);
    let (thinking, places) = thinking_and_places(&root, source, holds_one, model, transport, limit);
    let trouble = tool_trouble(&root, kind, model, transport, limit);
    Some(LoadedModel { window, thinking, places, trouble })
}

/// The levels that Eva tries on a server which says nothing about them, weakest first.
const TRIED_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];

/// Which effort levels vLLM takes for `model`, read from the prompt its chat template builds.
///
/// vLLM has no page that says it. So the same short message is rendered once per level with
/// `POST /tokenize`, which builds the prompt and generates nothing. A level the template does not
/// know is refused, and one it ignores gives the same prompt as every other level: then nothing is
/// known, and Eva asks for no level, as before. The weakest and a strong level decide that, so a
/// server whose model has no levels is asked twice and no more. A question without an answer says
/// nothing about a level, so then nothing at all is known until the next look.
fn rendered_levels(root: &str, model: &str, transport: &dyn Transport, limit: Duration) -> Thinking {
    let prompt = |level: &str| -> Rendered {
        let body = json!({
            "model": model,
            "messages": [{ "role": "user", "content": "Hello." }],
            "chat_template_kwargs": { "reasoning_effort": level },
        });
        let url = format!("{root}/tokenize");
        let resp = transport.request("POST", &url, &BTreeMap::new(), Some(body.to_string().as_bytes()), limit);
        match resp.status {
            200 => match parse_json(&resp.body).map(|mut doc| doc["tokens"].take()) {
                Some(tokens @ Value::Array(_)) => Rendered::Prompt(tokens),
                _ => Rendered::NoAnswer,
            },
            400 | 422 => Rendered::Refused,
            _ => Rendered::NoAnswer,
        }
    };
    let Rendered::Prompt(weakest) = prompt("low") else { return Thinking::Unknown };
    match prompt("high") {
        Rendered::Prompt(strong) if strong != weakest => {}
        _ => return Thinking::Unknown,
    }
    let mut taken = Vec::new();
    for level in TRIED_LEVELS {
        // The server has answered for the weakest and the strong one.
        if !matches!(level, "low" | "high") {
            match prompt(level) {
                Rendered::Prompt(_) => {}
                Rendered::Refused => continue,
                Rendered::NoAnswer => return Thinking::Unknown,
            }
        }
        taken.push(level);
    }
    Thinking::named(taken)
}

/// What came of building a prompt at one level.
enum Rendered {
    Prompt(Value),
    /// The template does not know the level.
    Refused,
    /// The server was busy, the time was up, or it has no such page.
    NoAnswer,
}

/// Both stand in the same answer of a server.
fn thinking_and_places(
    root: &str,
    source: ContextSource,
    holds_one: bool,
    model: &str,
    transport: &dyn Transport,
    limit: Duration,
) -> (Thinking, Option<usize>) {
    let count = |number: &Value| number.as_u64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n > 0);
    let ask = |method: &str, path: &str, body: Option<&[u8]>| {
        let resp = transport.request(method, &format!("{root}{path}"), &BTreeMap::new(), body, limit);
        parse_json(&resp.body).filter(|_| resp.status == 200)
    };
    let said = match source {
        ContextSource::Props if holds_one => ask("GET", "/props", None)
            .map(|props| (Thinking::from_props(&props), count(&props["total_slots"]))),
        ContextSource::Ollama => ask("POST", "/api/show", Some(json!({ "model": model }).to_string().as_bytes()))
            .map(|show| (Thinking::from_ollama(&show), None)),
        ContextSource::LmStudio => ask("GET", "/api/v1/models", None).and_then(|list| {
            let is_wanted = |row: &&Value| {
                let instances = row["loaded_instances"].as_array().into_iter().flatten();
                instances.map(|one| &one["id"]).chain([&row["key"]]).any(|id| id.as_str() == Some(model))
            };
            let row = list["models"].as_array()?.iter().find(is_wanted)?;
            let loaded = row["loaded_instances"].as_array().into_iter().flatten();
            let places = loaded.filter_map(|one| count(&one["config"]["parallel"])).min();
            Some((Thinking::from_lmstudio(row), places))
        }),
        _ => None,
    };
    said.unwrap_or_default()
}

/// The root of a model server on this computer, or `None` for any other address.
pub(crate) fn own_root(address: &str) -> Option<String> {
    let url = parse_url(&normalise_address(address).ok()?)?;
    // A path of its own may lead through a proxy to another service.
    (is_loopback(&url.host) && matches!(url.path.as_str(), "" | "/v1")).then(|| url.origin())
}

/// Lets requests through until `end`. A server that stalls must not hold up a turn once for
/// every question, and one page can answer several of them.
pub(crate) struct Until<'a> {
    transport: &'a dyn Transport,
    end: Instant,
    seen: Mutex<HashMap<String, HttpResponse>>,
}

impl<'a> Until<'a> {
    pub(crate) fn new(transport: &'a dyn Transport, limit: Duration) -> Self {
        Self { transport, end: Instant::now() + limit, seen: Mutex::default() }
    }
}

impl Transport for Until<'_> {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &BTreeMap<String, String>,
        body: Option<&[u8]>,
        timeout: Duration,
    ) -> HttpResponse {
        // The same page is asked for only once, and two questions to one page are two keys.
        let key = match body {
            Some(body) => format!("{method} {url} {}", String::from_utf8_lossy(body)),
            None => format!("{method} {url}"),
        };
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(resp) = seen.get(&key) {
            return resp.clone();
        }
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return HttpResponse::empty();
        }
        let resp = self.transport.request(method, url, headers, body, timeout.min(left));
        seen.insert(key, resp.clone());
        resp
    }

    fn is_listening(&self, port: u16, timeout: Duration) -> bool {
        self.transport.is_listening(port, timeout)
    }
}

/// Ollama lists `name:latest` for a model that is asked for as `name`.
fn same_model(listed: &str, wanted: &str) -> bool {
    listed == wanted || listed.strip_suffix(":latest") == Some(wanted)
}
