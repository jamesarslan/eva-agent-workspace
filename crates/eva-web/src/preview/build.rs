//! Preview answers for Build and harness connections: `/api/local/proofs`,
//! `/api/local/freehand/connection`. The preview never accepts sign-in callbacks.
//!
//! All fixture data is neutral (`demo-repo`, `web-app`, `api-service`, `/home/user`,
//! `127.0.0.1`). Callback bodies are rejected without parsing or echoing them.

use std::io;
use std::net::TcpStream;
use std::sync::Mutex;

use serde_json::{json, Value};

use super::{query_param, write_json, PreviewScenario};

#[derive(Clone, Debug)]
struct MockConnection {
    id: String,
    name: String,
    provider: String,
    model: String,
    auth_kind: String,
    active: bool,
    ready: bool,
    detail: String,
}

impl MockConnection {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "provider": self.provider,
            "model": self.model,
            "auth_kind": self.auth_kind,
            "active": self.active,
            "ready": self.ready,
            "detail": self.detail,
            "chatgpt_plan": self.uses_chatgpt_plan(),
        })
    }

    /// True when the connection runs on the person's ChatGPT plan (not an API key).
    fn uses_chatgpt_plan(&self) -> bool {
        self.provider == "openai-responses" && self.auth_kind == "chatgpt"
    }
}

/// Mutable Build / FreeHand state for one preview server.
pub(crate) struct BuildPreview {
    proofs: Vec<Value>,
    connections: Vec<MockConnection>,
}

impl BuildPreview {
    pub(super) fn today_proofs(&self) -> Vec<Value> {
        self.proofs.iter().take(20).map(|p| json!({
            "id":p["id"], "status":p["status"], "candidate_sha":p["candidate_sha"],
            "stage":p["stage"], "created_at":p["created_at"]
        })).collect()
    }

    pub fn new(scenario: PreviewScenario) -> Self {
        let proofs = if scenario == PreviewScenario::NothingSetUp {
            Vec::new()
        } else {
            seed_proofs()
        };
        let connections = vec![
            MockConnection {
                id: "vertex".to_string(),
                name: "Vertex AI".to_string(),
                provider: "vertex".to_string(),
                model: "gemini-2.5-pro".to_string(),
                auth_kind: "google".to_string(),
                active: true,
                ready: true,
                detail: "Example Vertex AI connection.".to_string(),
            },
            MockConnection {
                id: "chatgpt".to_string(),
                name: "ChatGPT".to_string(),
                provider: "openai-responses".to_string(),
                model: "gpt-5".to_string(),
                auth_kind: "chatgpt".to_string(),
                active: false,
                ready: false,
                detail: "Example only. ChatGPT sign-in is unavailable in this preview.".to_string(),
            },
            MockConnection {
                id: "anthropic".to_string(),
                name: "Anthropic".to_string(),
                provider: "anthropic".to_string(),
                model: "claude-sonnet-4".to_string(),
                auth_kind: "api_key".to_string(),
                active: false,
                ready: false,
                detail: "Example only. This preview does not use API keys.".to_string(),
            },
            MockConnection {
                id: "local".to_string(),
                name: "Local".to_string(),
                provider: "openai-chat".to_string(),
                model: "qwen3-coder".to_string(),
                auth_kind: "none".to_string(),
                active: false,
                ready: true,
                detail: "Example local model server.".to_string(),
            },
        ];
        Self {
            proofs,
            connections,
        }
    }
}

impl BuildPreview {
    /// FreeHand connection fields that `GET/PUT /api/settings/harness` reports in its `freehand` section.
    pub(crate) fn freehand_settings_fields(&self) -> Value {
        let active = self.connections.iter().find(|c| c.active);
        json!({
            "active_connection": active.map(|c| c.id.clone()),
            "active_connection_name": active.map(|c| c.name.clone()),
            "active_is_chatgpt": active.is_some_and(MockConnection::uses_chatgpt_plan),
            "chatgpt_signed_in": false,
            "sign_in_preview": true,
            "connections": self.connections.iter().map(MockConnection::to_json).collect::<Vec<Value>>(),
        })
    }
}

fn seed_proofs() -> Vec<Value> {
    vec![
        json!({
            "schema_version": 1,
            "id": "proof-demo-verified",
            "run_id": "run-proof-verified-01",
            "factory": "demo-app",
            "stage": "proof_verify",
            "status": "verified",
            "candidate_sha": "a1b2c3d4e5f60718",
            "base_commit": "0011223344556677",
            "working_tree_dirty": false,
            "created_at": "2026-12-08T18:10:00Z",
            "summary": "All command checks passed, browser screenshot captured, and the fresh verifier approved.",
            "reasons": [],
            "command_checks": [
                {
                    "command": "cargo test --locked",
                    "outcome": "pass",
                    "exit_code": 0,
                    "timed_out": false,
                    "output_excerpt": "test result: ok. 42 passed; 0 failed; 0 ignored"
                }
            ],
            "runtime_artifacts": [
                {
                    "url": "http://127.0.0.1:4173/",
                    "kind": "browser_cdp",
                    "status": "captured",
                    "screenshot_path": "/home/user/.workbench-cli/artifacts/run-proof-verified-01/browser-0.png",
                    "console_errors": [],
                    "detail": "Loaded with 0 console errors."
                }
            ],
            "fresh_verifier": {
                "status": "verified",
                "raw_verdict": "SAFE",
                "summary": "Diff matches the task scope and all tests passed on this commit."
            },
            "artifact_paths": [
                "/home/user/.workbench-cli/artifacts/run-proof-verified-01/browser-0.png"
            ]
        }),
        json!({
            "schema_version": 1,
            "id": "proof-demo-unproven",
            "run_id": "run-proof-unproven-02",
            "factory": "web-app",
            "stage": "proof_verify",
            "status": "unproven",
            "candidate_sha": "b2c3d4e5f6071829",
            "base_commit": "0011223344556677",
            "working_tree_dirty": false,
            "created_at": "2026-12-08T18:45:00Z",
            "summary": "Command checks passed, but the required runtime screenshot was unavailable.",
            "reasons": [
                "Required browser artifact could not be captured from 127.0.0.1:4173."
            ],
            "command_checks": [
                {
                    "command": "npm test",
                    "outcome": "pass",
                    "exit_code": 0,
                    "timed_out": false,
                    "output_excerpt": "18 passing (1.2s)"
                }
            ],
            "runtime_artifacts": [
                {
                    "url": "http://127.0.0.1:4173/",
                    "kind": "browser_cdp",
                    "status": "unavailable",
                    "screenshot_path": null,
                    "console_errors": [],
                    "detail": "Headless browser endpoint was not reachable."
                }
            ],
            "fresh_verifier": {
                "status": "unproven",
                "raw_verdict": "WARN",
                "summary": "Missing required screenshot evidence; held for human review."
            }
        }),
        json!({
            "schema_version": 1,
            "id": "proof-demo-failed",
            "run_id": "run-proof-failed-03",
            "factory": "api-service",
            "stage": "proof_verify",
            "status": "failed",
            "candidate_sha": "c3d4e5f60718293a",
            "base_commit": "0011223344556677",
            "working_tree_dirty": false,
            "created_at": "2026-12-08T19:15:00Z",
            "summary": "Protected path Cargo.lock was changed and one unit test failed.",
            "reasons": [
                "Protected path violation: Cargo.lock",
                "Command check failed: cargo test (exit 101)"
            ],
            "command_checks": [
                {
                    "command": "cargo test",
                    "outcome": "fail",
                    "exit_code": 101,
                    "timed_out": false,
                    "output_excerpt": "FAILED: auth::rejects_expired_token"
                }
            ],
            "runtime_artifacts": [],
            "fresh_verifier": {
                "status": "failed",
                "raw_verdict": "BLOCK",
                "summary": "Candidate modified a protected file and failed unit tests."
            }
        }),
    ]
}

fn body_json(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or(Value::Null)
}

fn match_connection_index(connections: &[MockConnection], raw: &str) -> Option<usize> {
    let key = raw.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    if let Some(idx) = connections
        .iter()
        .position(|c| c.id.eq_ignore_ascii_case(&key) || c.name.eq_ignore_ascii_case(&key))
    {
        return Some(idx);
    }
    let canonical = match key.as_str() {
        "openai-responses" | "openai" | "chatgpt" => "chatgpt",
        "vertex" | "vertex ai" | "google" => "vertex",
        "anthropic" => "anthropic",
        "local" | "openai-chat" => "local",
        _ => return None,
    };
    connections.iter().position(|c| c.id == canonical)
}


/// Answers Build routes. Returns `Ok(true)` when the request was handled.
pub(crate) fn handle(
    stream: &mut TcpStream,
    method: &str,
    path: &str,
    query: &str,
    body: &[u8],
    state: &Mutex<BuildPreview>,
) -> io::Result<bool> {
    let is_get = method == "GET" || method == "HEAD";
    let head_only = method == "HEAD";

    if path == "/api/local/proofs" && is_get {
        let run_filter = query_param(query, "run_id").unwrap_or_default();
        let session_filter = query_param(query, "session_id").unwrap_or_default();
        let factory_filter = query_param(query, "factory").unwrap_or_default();
        let st = state.lock().unwrap_or_else(|e| e.into_inner());
        let proofs: Vec<Value> = st
            .proofs
            .iter()
            .filter(|p| {
                (run_filter.is_empty() || p["run_id"].as_str() == Some(run_filter.as_str()))
                    && (session_filter.is_empty()
                        || p["session_id"].as_str() == Some(session_filter.as_str()))
                    && (factory_filter.is_empty()
                        || p["factory"].as_str() == Some(factory_filter.as_str()))
            })
            .cloned()
            .collect();
        write_json(stream, "200 OK", &json!({ "proofs": proofs }), head_only)?;
        return Ok(true);
    }

    if path == "/api/local/freehand/connection" && method == "POST" {
        let input = body_json(body);
        let target = input["connection"].as_str().unwrap_or("").trim().to_string();
        if target.is_empty() {
            write_json(
                stream,
                "400 Bad Request",
                &json!({
                    "error": "Choose a FreeHand connection to switch to.",
                    "code": "missing_connection"
                }),
                false,
            )?;
            return Ok(true);
        }
        let model_override = input["model"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        let mut st = state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(idx) = match_connection_index(&st.connections, &target) else {
            write_json(
                stream,
                "400 Bad Request",
                &json!({
                    "error": "Unknown FreeHand connection.",
                    "code": "unknown_connection"
                }),
                false,
            )?;
            return Ok(true);
        };

        for (i, conn) in st.connections.iter_mut().enumerate() {
            conn.active = i == idx;
        }
        if let Some(m) = model_override {
            st.connections[idx].model = m;
        }
        let active = st.connections[idx].clone();
        let connections_json: Vec<Value> = st.connections.iter().map(MockConnection::to_json).collect();
        let message = format!("Selected the {} example. No account was contacted.", active.name);
        write_json(
            stream,
            "200 OK",
            &json!({
                "ok": true,
                "active_connection": active.id,
                "provider": active.provider,
                "model": active.model,
                "chatgpt_signed_in": false,
                "message": message,
                "status_line": message,
                "connections": connections_json,
            }),
            false,
        )?;
        return Ok(true);
    }

    if method == "POST" && matches!(path, "/api/local/freehand/callback-relay" | "/api/local/oauth/relay-callback") {
        write_json(
            stream,
            "403 Forbidden",
            &json!({ "ok": false, "code": "preview_only", "error": "Sign-in callbacks are disabled in this preview." }),
            false,
        )?;
        return Ok(true);
    }

    Ok(false)
}
