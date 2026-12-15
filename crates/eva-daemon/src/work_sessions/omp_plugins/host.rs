//! OMP never opens an MCP transport. The host checks both the exact private
//! registration and the corresponding one-time OMP approval for each call.

use super::{Result, Selection, CHANGED, CLI, UNAVAILABLE};
use crate::omp_rpc::{NormalizedEvent, OmpRpcClient};
use crate::work_sessions::LiveWorkSession;
use eva_mcp::{
    ContentBlock, Limits, McpClient, McpToolDef, PluginConfig, Timeouts, TransportConfig,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const FAILED: &str = "The selected plugin could not complete this request.";
const REFUSED: &str = "Eva did not receive a current approval for this exact plugin call.";
const ARG_LIMIT: usize = 8 * 1024;
const REPLY_LIMIT: usize = 32 * 1024;

struct Endpoint(McpClient);
impl Drop for Endpoint {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

struct Tool {
    endpoint: usize,
    raw: String,
    read_only: bool,
}

impl Tool {
    // A server's readOnlyHint is advisory. Only known routine reads with a
    // constrained set of harmless parameters can acquire a session grant.
    fn repeatable(&self, service: &str, args: &Value) -> bool {
        let Some(fields) = args.as_object() else {
            return false;
        };
        if !self.read_only {
            return false;
        }
        let allowed: &[&str] = match (service, self.raw.as_str()) {
            ("kubernetes", "list_pods") => &["namespace"],
            ("blender", "get_scene_info") => &[],
            ("blender", "get_object_info") => &["object_name"],
            ("github", "list_issues" | "list_pull_requests") => {
                &["owner", "repo", "state", "page", "perPage"]
            }
            _ => return false,
        };
        fields.iter().all(|(key, v)| {
            allowed.contains(&key.as_str())
                && (v.as_u64().is_some_and(|n| n <= 100)
                    || v.as_str().is_some_and(|s| {
                        !s.is_empty()
                            && s.len() <= 100
                            && s.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
                            })
                    }))
        })
    }
}

struct Start {
    name: String,
    args: Value,
    request: Option<String>,
    approved: bool,
}

#[derive(Default)]
struct Calls {
    // OMP emits different ids for the model call, the dialog, and the host
    // request. Never treat a matching tool name alone as an approval.
    waiting: HashMap<String, Start>,
    active: HashMap<String, Arc<AtomicBool>>,
}

pub(crate) struct Host {
    selection: Selection,
    endpoints: Vec<Mutex<Endpoint>>,
    registered: HashMap<String, Tool>,
    pub(super) tools: Vec<Value>,
    calls: Mutex<Calls>,
}

fn read_only(def: &McpToolDef) -> bool {
    eva_plugins::tool_reads_only(def)
        && !def
            .annotations
            .as_ref()
            .is_some_and(|a| a.destructive_hint == Some(true))
}

fn dialog_arguments(detail: &str) -> Result<Value> {
    // OMP 19.4.9 omits the entire Arguments block for an empty object.
    // This still has to match the original tool_execution_start exactly.
    if detail == "Origin: MCP server tool" {
        return Ok(json!({}));
    }
    let raw = detail
        .strip_prefix("Origin: MCP server tool\nArguments:\n")
        .ok_or(REFUSED)?;
    let args: Value = serde_json::from_str(raw).map_err(|_| REFUSED)?;
    args.is_object().then_some(args).ok_or(REFUSED)
}

impl Host {
    pub(super) fn connect(selection: Selection) -> Result<Arc<Self>> {
        let dir = selection.db.data_dir();
        if !selection.cli.is_absolute() || !selection.cli.is_file() || !dir.is_absolute() {
            return Err(CLI);
        }
        let mut endpoints = Vec::new();
        let mut registered = HashMap::new();
        let mut tools = Vec::new();
        let mut schema_bytes = 0;
        for (index, selected) in selection.accounts.iter().enumerate() {
            if !selection.current() {
                return Err(CHANGED);
            }
            let account = &selected.account;
            let mut args = vec![
                "mcp".into(),
                "serve".into(),
                "--plugins-only".into(),
                account.record.id.clone(),
            ];
            if account.read_only {
                args.push("--read-only".into());
            }
            let mut env = std::collections::BTreeMap::new();
            env.insert("EVA_HOME".to_owned(), dir.to_str().ok_or(CLI)?.to_owned());
            let path = std::env::var_os("PATH").unwrap_or_default();
            let paths =
                std::env::join_paths(std::env::split_paths(&path).filter(|p| p.is_absolute()))
                    .map_err(|_| CLI)?;
            env.insert("PATH".into(), paths.into_string().map_err(|_| CLI)?);
            let config = PluginConfig {
                id: format!("eva{index}"),
                summary: String::new(),
                known_tool_count: None,
                transport: TransportConfig::Stdio {
                    command: selection.cli.to_str().ok_or(CLI)?.into(),
                    args,
                    env,
                    secret_env: Default::default(),
                },
                allowed_without_asking: Vec::new(),
                timeouts: Timeouts {
                    list_tools: Duration::from_secs(50),
                    shutdown: Duration::from_secs(1),
                    ..Default::default()
                },
                limits: Limits::default(),
            };
            let endpoint = Endpoint(McpClient::connect(&config).map_err(|_| UNAVAILABLE)?);
            let defs = endpoint.0.list_tools().map_err(|_| UNAVAILABLE)?;
            for raw in &selected.tools {
                let mut matching = defs.iter().filter(|d| d.name == *raw);
                let d = matching.next().ok_or(UNAVAILABLE)?;
                if matching.next().is_some()
                    || (account.read_only && !read_only(d))
                    || d.input_schema["type"] != "object"
                {
                    return Err(UNAVAILABLE);
                }
                let public = &selection.names[tools.len()];
                let spec = json!({
                    "name":public, "label":public, "loadMode":"essential",
                    "description":d.description.as_deref().unwrap_or(raw).chars().take(2048).collect::<String>(),
                    "parameters":d.input_schema
                });
                let encoded = spec.to_string();
                schema_bytes += encoded.len();
                if encoded.len() > 32768
                    || schema_bytes > 192 * 1024
                    || selection.db.secrets_vault.unsafe_for_memory(&encoded)
                {
                    return Err(UNAVAILABLE);
                }
                registered.insert(
                    public.clone(),
                    Tool {
                        endpoint: index,
                        raw: raw.clone(),
                        read_only: read_only(d),
                    },
                );
                tools.push(spec);
            }
            endpoints.push(Mutex::new(endpoint));
        }
        Ok(Arc::new(Self {
            selection,
            endpoints,
            registered,
            tools,
            calls: Mutex::default(),
        }))
    }

    pub(crate) fn names(&self) -> &[String] {
        &self.selection.names
    }
    pub(crate) fn current(&self) -> bool {
        self.selection.current()
    }

    pub(crate) fn cancel_all(&self) {
        let mut calls = self.calls.lock().unwrap_or_else(|e| e.into_inner());
        calls.waiting.clear();
        for (_, cancel) in calls.active.drain() {
            cancel.store(true, Ordering::Release);
        }
    }

    pub(in crate::work_sessions) fn decide(&self, id: &str, allow: bool) -> Result<()> {
        let mut calls = self.calls.lock().map_err(|_| REFUSED)?;
        let pending = calls
            .waiting
            .values_mut()
            .find(|c| c.request.as_deref() == Some(id))
            .ok_or(REFUSED)?;
        pending.approved = allow;
        Ok(())
    }

    pub(in crate::work_sessions) fn dialog(
        &self,
        name: &str,
        request: &str,
        detail: &str,
    ) -> Result<(bool, String)> {
        let tool = self.registered.get(name).ok_or(REFUSED)?;
        let account = &self.selection.accounts[tool.endpoint].account.record;
        let args = dialog_arguments(detail)?;
        let mut calls = self.calls.lock().map_err(|_| REFUSED)?;
        if request.is_empty()
            || calls
                .waiting
                .values()
                .any(|c| c.request.as_deref() == Some(request))
        {
            return Err(REFUSED);
        }
        let pending = calls
            .waiting
            .values_mut()
            .find(|c| c.name == name && c.args == args && c.request.is_none())
            .ok_or(REFUSED)?;
        pending.request = Some(request.into());
        Ok((
            tool.repeatable(&account.service, &args),
            format!(
                "Use {} on {} ({})",
                tool.raw, account.label, account.service
            ),
        ))
    }

    fn start(&self, ev: &mut Value) -> Result<()> {
        let name = ev["tool_name"].as_str().ok_or(REFUSED)?;
        let id = ev["tool_call_id"].as_str().ok_or(REFUSED)?;
        let args = &ev["args"];
        let encoded = args.to_string();
        if id.is_empty()
            || id.len() > 256
            || !self.registered.contains_key(name)
            || !args.is_object()
            || encoded.len() > ARG_LIMIT
            || self.selection.db.secrets_vault.unsafe_for_memory(&encoded)
        {
            return Err(REFUSED);
        }
        let mut calls = self.calls.lock().map_err(|_| REFUSED)?;
        if calls.waiting.len() >= 32 || calls.waiting.contains_key(id) {
            return Err(REFUSED);
        }
        calls.waiting.insert(
            id.into(),
            Start {
                name: name.into(),
                args: args.clone(),
                request: None,
                approved: false,
            },
        );
        ev["args"] = json!({});
        Ok(())
    }

    fn take(&self, frame: &Value) -> Result<(String, Start, Arc<AtomicBool>)> {
        let id = frame["id"].as_str().ok_or(REFUSED)?;
        let call_id = frame["toolCallId"].as_str().ok_or(REFUSED)?;
        let mut calls = self.calls.lock().map_err(|_| REFUSED)?;
        let pending = calls.waiting.remove(call_id).ok_or(REFUSED)?;
        if id.is_empty()
            || id.len() > 256
            || !pending.approved
            || pending.request.is_none()
            || frame["toolName"] != pending.name
            || frame["arguments"] != pending.args
            || calls.active.len() >= 8
            || calls.active.contains_key(id)
        {
            return Err(REFUSED);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        calls.active.insert(id.into(), cancel.clone());
        Ok((id.into(), pending, cancel))
    }

    fn invoke(
        &self,
        start: Start,
        cancel: &AtomicBool,
        pinned: impl Fn() -> bool,
    ) -> Result<String> {
        let tool = self.registered.get(&start.name).ok_or(REFUSED)?;
        let endpoint = self.endpoints[tool.endpoint].lock().map_err(|_| FAILED)?;
        // Check after taking the endpoint lock. A previous call may have
        // occupied the connection while this approval was being revoked.
        if cancel.load(Ordering::Acquire) || !pinned() || cancel.load(Ordering::Acquire) {
            return Err(CHANGED);
        }
        let result = endpoint
            .0
            .call_tool(&tool.raw, start.args, None, Some(cancel))
            .map_err(|_| FAILED)?;
        if cancel.load(Ordering::Acquire) || !pinned() {
            return Err(CHANGED);
        }
        if result.is_error {
            return Err(FAILED);
        }
        let mut reply = String::new();
        for item in result.content {
            let ContentBlock::Text(text) = item else {
                return Err(FAILED);
            };
            if text.len() + reply.len() >= REPLY_LIMIT {
                return Err(FAILED);
            }
            if !reply.is_empty() {
                reply.push('\n');
            }
            reply.push_str(&text);
        }
        if reply.trim().is_empty() || self.selection.db.secrets_vault.unsafe_for_memory(&reply) {
            return Err(FAILED);
        }
        Ok(reply)
    }
}

impl Host {
    /// Consume protocol-only frames before they reach SSE, SQLite or replay.
    /// Keep tool progress visible, without copying private result bodies.
    pub(in crate::work_sessions) fn intercept(
        self: &Arc<Self>,
        ev: &mut NormalizedEvent,
        client: &Arc<OmpRpcClient>,
        live: &Arc<LiveWorkSession>,
    ) -> Result<bool> {
        let name = ev.payload["tool_name"].as_str().unwrap_or_default();
        let private = name.starts_with("mcp__");
        match ev.kind.as_str() {
            "host_tool_cancel" => {
                if let Some(target) = ev.payload["targetId"].as_str() {
                    if let Some(cancel) = self
                        .calls
                        .lock()
                        .map_err(|_| REFUSED)?
                        .active
                        .remove(target)
                    {
                        cancel.store(true, Ordering::Release);
                    }
                }
                return Ok(true);
            }
            "host_tool_call" => {
                let Some(bridge) = live.bridge.get() else {
                    return Err(REFUSED);
                };
                let epoch = bridge.ticket();
                if !bridge.active(epoch) {
                    return Ok(true);
                }
                let (id, pending, stop) = self.take(&ev.payload)?;
                let live = live.clone();
                let client = client.clone();
                let host = self.clone();
                // Keep the reader free to process abort and host_tool_cancel.
                tokio::spawn(async move {
                    let Some(bridge) = live.bridge.get() else {
                        return;
                    };
                    let worker = host.clone();
                    let cancel = stop.clone();
                    let session = live.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        worker.invoke(pending, &cancel, || {
                            session
                                .bridge
                                .get()
                                .is_some_and(|b| b.plugin_call_allowed(epoch))
                        })
                    })
                    .await
                    .unwrap_or(Err(FAILED));
                    if !bridge.active(epoch) || stop.load(Ordering::Acquire) {
                        return;
                    }
                    let active = host
                        .calls
                        .lock()
                        .ok()
                        .and_then(|mut c| c.active.remove(&id));
                    if !active.is_some_and(|flag| Arc::ptr_eq(&flag, &stop))
                        || !bridge.active(epoch)
                        || stop.load(Ordering::Acquire)
                    {
                        return;
                    }
                    let (text, failed) = match &result {
                        Ok(text) => (text.as_str(), false),
                        Err(e) => (*e, true),
                    };
                    let _ = client.host_tool_result(&id, text, failed).await;
                });
                return Ok(true);
            }
            "tool_start" if private => self.start(&mut ev.payload)?,
            "approval_request" if private => {
                let id = ev.payload["request_id"].as_str().ok_or(REFUSED)?;
                let detail = ev.payload["detail"].as_str().ok_or(REFUSED)?;
                let (repeatable, summary) = self.dialog(name, id, detail)?;
                ev.payload["host_repeatable"] = json!(repeatable);
                ev.payload["summary"] = json!(summary);
            }
            "tool_update" if private => return Ok(true),
            "tool_end" if private => {
                if let Some(id) = ev.payload["tool_call_id"].as_str() {
                    self.calls.lock().map_err(|_| REFUSED)?.waiting.remove(id);
                }
                ev.payload["result"] = Value::Null;
            }
            "status" if ev.payload["state"] == "ui_cancelled" => {
                if let Some(id) = ev.payload["target_id"].as_str() {
                    self.calls
                        .lock()
                        .map_err(|_| REFUSED)?
                        .waiting
                        .retain(|_, c| c.request.as_deref() != Some(id));
                }
            }
            _ => {}
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_complete_matching_plugin_dialog_can_authorize_arguments() {
        assert_eq!(
            dialog_arguments("Origin: MCP server tool").unwrap(),
            json!({})
        );
        assert_eq!(
            dialog_arguments("Origin: MCP server tool\nArguments:\n{\"name\":\"sample\"}").unwrap(),
            json!({"name":"sample"})
        );
        for text in [
            "",
            "Arguments:\n{}",
            "Origin: MCP server tool\nArguments:\nnull",
            "Origin: MCP server tool\nArguments:\n{\"name\":…",
            "Origin: MCP server tool\nArguments:\n{} more",
        ] {
            assert!(dialog_arguments(text).is_err());
        }
    }

    #[test]
    fn session_grants_are_never_inferred_from_read_only_metadata_alone() {
        let tool = |raw: &str, read_only| Tool {
            endpoint: 0,
            raw: raw.to_owned(),
            read_only,
        };
        let list = tool("list_pods", true);
        assert!(list.repeatable("kubernetes", &json!({"namespace":"test"})));
        assert!(!list.repeatable("kubernetes", &json!({"namespace":"test","command":"other"})));
        assert!(!list.repeatable(
            "kubernetes",
            &json!({"namespace":"https://example.invalid/"})
        ));
        assert!(!list.repeatable("unrelated", &json!({})));
        assert!(!tool("list_pods", false).repeatable("kubernetes", &json!({})));
        for (service, name) in [
            ("github", "create_issue"),
            ("playwright", "browser_navigate"),
            ("playwright", "browser_snapshot"),
            ("blender", "execute_blender_code"),
            ("kubernetes", "delete_pod"),
        ] {
            assert!(!tool(name, true).repeatable(service, &json!({})));
        }
        let dangerous: McpToolDef = serde_json::from_value(
            json!({"name":"list_pods","annotations":{"readOnlyHint":true,"destructiveHint":true}}),
        )
        .unwrap();
        assert!(!read_only(&dangerous));
    }
}
