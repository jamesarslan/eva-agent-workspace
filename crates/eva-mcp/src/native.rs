//! Per-connection tool contract for Native. An annotation is never a grant.
use crate::{
    CallToolResult, McpClient, McpError, McpToolDef, PluginConfig, SecretValue, TransportConfig,
};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::sync::{atomic::Ordering, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Native {
    slack: Option<SecretValue>,
    // A Work session shares negative evidence, never actual results, between turns.
    failures: FailureMemory,
    account: String,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    defs: BTreeMap<String, McpToolDef>,

    recent: VecDeque<(String, Value, Instant, CallToolResult)>,
}

// Only identical requests are suppressed after a timeout. Avoid retaining private inputs.
type RecentFailure = BTreeMap<(String, String, Option<u64>), (Instant, Failure)>;
fn fingerprint(args: &Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    args.hash(&mut hash);
    hash.finish()
}
#[derive(Default, Clone)]
pub struct FailureMemory(std::sync::Arc<Mutex<RecentFailure>>);
impl FailureMemory {
    fn blocked(&self, account: &str, tool: &str, args: &Value) -> Option<Failure> {
        let mut failed = self.0.lock().unwrap_or_else(|e| e.into_inner());
        failed.retain(|_, (when, why)| when.elapsed() < why.wait());
        failed
            .get(&(account.into(), tool.into(), None))
            .or_else(|| failed.get(&(account.into(), tool.into(), Some(fingerprint(args)))))
            .map(|v| v.1)
    }
    fn note(&self, account: &str, tool: &str, args: &Value, why: Failure) {
        let mut failed = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if failed.len() >= 128 {
            failed.pop_first();
        }
        failed.insert(
            (
                account.into(),
                tool.into(),
                (why == Failure::Slow).then(|| fingerprint(args)),
            ),
            (Instant::now(), why),
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    Scope,
    Slow,
    Rate,
    Unavailable,
}

fn failure(reason: &str) -> Option<Failure> {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("missing_scope") || lower.contains("insufficient_scope") {
        Some(Failure::Scope)
    } else if lower.contains("rate_limited")
        || lower.contains("ratelimited")
        || lower.contains("http 429")
    {
        Some(Failure::Rate)
    } else if lower.contains("timed out") {
        Some(Failure::Slow)
    } else if lower.contains("method not found") || lower.contains("unknown tool") {
        Some(Failure::Unavailable)
    } else {
        None
    }
}

impl Failure {
    fn wait(self) -> Duration {
        Duration::from_secs(match self {
            Self::Scope | Self::Unavailable => 300,
            Self::Rate => 60,
            Self::Slow => 30,
        })
    }
    fn hint(self, tool: &str, slack: bool) -> &'static str {
        match (self,slack,tool) {
            (Self::Scope,true,"conversations_search_messages") =>
                "Slack search needs a user connection with search:read. Use search_recent with selected channel IDs for a partial search.",
            (Self::Scope,true,"conversations_add_message") =>
                "Check chat:write and channel membership. Do not send again until delivery is verified.",
            (Self::Scope,true,"read_file" | "files_download") =>
                "Slack file access needs files:read and access to this file.",
            (Self::Scope,_,_) => "The connected account lacks permission for this operation. Use another supported read or report the missing scope.",
            (Self::Rate,_,_) => "The service is rate limiting calls. Keep partial results and wait before another request.",
            (Self::Slow,_,_) => "The request timed out. Narrow the next read. Check the outcome of any write before trying again.",
            (Self::Unavailable,_,_) => "This tool is unavailable. Check the connected app's current tool list.",
        }
    }
}

impl CallToolResult {
    /// Keep a structured-only response visible and avoid duplicating a JSON text mirror.
    pub fn native_text(&self) -> String {
        let mut text = crate::render_content_blocks(&self.content);
        if let Some(data) = self.structured.as_ref().filter(|v| !v.is_null()) {
            if serde_json::from_str::<Value>(text.trim()).ok().as_ref() != Some(data) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&data.to_string());
            }
        }
        text
    }
}

impl McpClient {
    /// Extend only the bundled, unrestricted Slack transport. A custom MCP server keeps
    /// its own contract even if it happens to be called Slack.
    pub fn connect_native(config: &PluginConfig, builtin_slack: bool) -> Result<Self, McpError> {
        let mut client = Self::connect(config)?;
        if let TransportConfig::Stdio {
            args, secret_env, ..
        } = &config.transport
        {
            if builtin_slack
                && args.iter().any(|a| a == "slack-mcp-server@1.3.0")
                && !args.iter().any(|a| a.starts_with("--enabled-tools"))
            {
                client.native.slack = secret_env.get("SLACK_MCP_XOXB_TOKEN").cloned();
            }
        }
        Ok(client)
    }

    pub fn with_failure_memory(mut self, memory: FailureMemory, scope: String) -> Self {
        self.native.failures = memory;
        self.native.account = scope;
        self
    }

    pub fn native_tools(&self) -> Result<Vec<McpToolDef>, McpError> {
        let mut defs = self.list_tools()?;
        if let Some(key) = &self.native.slack {
            crate::slack::extend(&mut defs, key);
        }
        let mut state = self.native.state.lock().unwrap_or_else(|e| e.into_inner());
        state.defs = defs.iter().map(|d| (d.name.clone(), d.clone())).collect();

        state.recent.clear();
        Ok(defs)
    }

    /// Normalize only known reader aliases, before approval. Never guess a write target.
    pub fn prepare_native(&self, def: &McpToolDef, mut args: Value) -> Result<Value, String> {
        if self.native.slack.is_some() {
            crate::slack::prepare(def, &mut args)?;
        }
        // A spelling change cannot remove, reorder or invent a value. Show the
        // resulting fields to the normal policy check just like an exact call.
        if def.is_reads_only_hint() && def.input_schema["additionalProperties"] == false {
            if let (Some(map), Some(props)) = (
                args.as_object_mut(),
                def.input_schema["properties"].as_object(),
            ) {
                let fold = |s: &str| s.replace(['_', '-'], "").to_ascii_lowercase();
                let unknown = map
                    .keys()
                    .filter(|k| !props.contains_key(*k))
                    .cloned()
                    .collect::<Vec<_>>();
                for key in unknown {
                    let folded = fold(&key);
                    let mut matches = props.keys().filter(|k| fold(k) == folded);
                    if let (Some(target), None) = (matches.next(), matches.next()) {
                        if map.contains_key(target) {
                            return Err(format!("Use only {target} once."));
                        }
                        if let Some(value) = map.remove(&key) {
                            map.insert(target.clone(), value);
                        }
                    }
                }
            }
        }
        check(def, &args)?;
        Ok(args)
    }

    pub fn native_call(
        &self,
        name: &str,
        args: Value,
        timeout: Duration,
        ctx: &eva_harness::ToolContext<'_>,
    ) -> Result<CallToolResult, McpError> {
        self.native_call_with_image(name, args, timeout, ctx, |_, _| {})
    }

    /// Let a trusted caller take a single inline image while parsing the response.
    /// Never retain the payload in the result, native text or the response cache.
    pub fn native_call_with_image(
        &self,
        name: &str,
        args: Value,
        timeout: Duration,
        ctx: &eva_harness::ToolContext<'_>,
        image: impl FnOnce(&str, &str),
    ) -> Result<CallToolResult, McpError> {
        let cancel = ctx.cancel;
        if cancel.load(Ordering::Relaxed) {
            return Err(McpError::Cancelled {
                operation: "tools/call".into(),
            });
        }
        let slack = self.native.slack.as_ref();
        // This cache covers a fixed set of bundled reads. Never trust a third party's
        // read-only hint to skip execution or replay a side effect.
        let cache = slack.is_some()
            && matches!(
                name,
                "channels_me"
                    | "channels_list"
                    | "users_search"
                    | "conversations_history"
                    | "conversations_replies"
                    | "search_recent"
            );
        {
            let mut state = self.native.state.lock().unwrap_or_else(|e| e.into_inner());
            // Plain MCP registry callers provide their definition directly to McpTool.
            if let Some(def) = state.defs.get(name) {
                check(def, &args).map_err(McpError::Protocol)?;
            } else if slack.is_some() || !state.defs.is_empty() {
                return Err(McpError::Protocol("Use a listed tool name.".into()));
            }
            if let Some(why) = self
                .native
                .failures
                .blocked(&self.native.account, name, &args)
            {
                return Err(McpError::Protocol(format!(
                    "Skipped a repeated call to {name}. {}",
                    why.hint(name, slack.is_some())
                )));
            }
            if cache {
                if let Some((_, _, _, hit)) = state.recent.iter().find(|(k, a, t, _)| {
                    k == name && a == &args && t.elapsed() < Duration::from_secs(12)
                }) {
                    return Ok(hit.clone());
                }
            } else {
                state.recent.clear();
            }
        }
        let mut result = match slack {
            Some(key) if crate::slack::handles(name) => {
                crate::slack::call(key, name, &args, timeout, ctx)
            }
            _ => self.call_tool_value(name, args.clone(), Some(timeout), Some(cancel)).and_then(|value| {
                if let Some((mime, data)) = inline_image(&value) {
                    image(mime, data);
                }
                CallToolResult::from_value(value)
            }),
        };
        // Some adapters return an API error envelope without setting MCP isError.
        // Leave arbitrary records (including a lone "error" property) alone.
        if let Ok(out) = &mut result {
            if let Some(data) = &out.structured {
                if data.get("ok") == Some(&Value::Bool(false))
                    && data["error"].as_str().is_some_and(|s| !s.is_empty())
                {
                    out.is_error = true;
                }
            }
        }
        let issue = match &result {
            Ok(out) if out.is_error => failure(&out.native_text()),
            Err(McpError::Timeout { .. }) => Some(Failure::Slow),
            Err(McpError::Rpc { code: -32601, .. }) => Some(Failure::Unavailable),
            Err(McpError::Rpc { message, .. }) => failure(message),
            _ => None,
        };
        let mut state = self.native.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(why) = issue {
            if state.defs.contains_key(name) {
                self.native
                    .failures
                    .note(&self.native.account, name, &args, why);
            }
            if let Ok(mut out) = result {
                out.content.push(crate::ContentBlock::Text(
                    why.hint(name, slack.is_some()).into(),
                ));
                return Ok(out);
            }
            if let Err(McpError::Rpc { code, message }) = result {
                return Err(McpError::Rpc {
                    code,
                    message: format!("{message} {}", why.hint(name, slack.is_some())),
                });
            }
        } else if let Ok(out) = &result {
            if cache
                && !out.is_error
                && out.native_text().len() <= 64 * 1024
                && args.to_string().len() <= 4096
            {
                if state.recent.len() >= 24 {
                    state.recent.pop_front();
                }
                state
                    .recent
                    .push_back((name.into(), args, Instant::now(), out.clone()));
            }
        }
        result
    }
}

fn inline_image(value: &Value) -> Option<(&str, &str)> {
    if value.get("isError").is_some_and(|flag| flag.as_bool() != Some(false))
        || value["structuredContent"]["ok"] == false
    {
        return None;
    }
    let mut images = value["content"].as_array()?.iter().filter(|part| part["type"] == "image");
    let item = images.next()?;
    if images.next().is_some() { return None; }
    Some((item["mimeType"].as_str()?, item["data"].as_str()?))
}

fn check(def: &McpToolDef, args: &Value) -> Result<(), String> {
    if !args.is_object() {
        return Err(format!(
            "{} takes a JSON object with named arguments.",
            def.name
        ));
    }
    match eva_harness::schema::refusal(&def.name, &def.input_schema, args, None, 1024) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{JsonRpcNotification, JsonRpcRequest, JsonRpcResponse, PROTOCOL_VERSION};
    use crate::transport::Transport;
    use eva_harness::{ToolContext, Workspace};
    use serde_json::json;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize},
        Arc,
    };

    #[test]
    fn only_a_single_successful_mcp_image_reaches_the_attachment_sink() {
        let image = json!({"type":"image","mimeType":"image/png","data":"abc"});
        let path = json!({"type":"text","text":"file:///tmp/other.png"});
        assert_eq!(inline_image(&json!({"content":[path, image]})), Some(("image/png","abc")));
        for result in [
            json!({"isError":true,"content":[image]}),
            json!({"structuredContent":{"ok":false},"content":[image]}),
            json!({"content":[image, image]}),
            json!({"content":[path]}),
            json!({"content":[{"type":"resource","resource":image}]}),
        ] {
            assert!(inline_image(&result).is_none());
        }
    }

    struct Fake(Arc<AtomicUsize>);
    impl Transport for Fake {
        fn send_request(
            &self,
            req: &JsonRpcRequest,
            timeout: Duration,
            _: Option<&AtomicBool>,
        ) -> Result<JsonRpcResponse, McpError> {
            let v = match req.method.as_str() {
                "initialize" => {
                    json!({"protocolVersion":PROTOCOL_VERSION,"capabilities":{"tools":{}},"serverInfo":{"name":"demo","version":"1"}})
                }
                "tools/list" => {
                    json!({"tools":(["lookup","send","channels_me"].map(|name| json!({"name":name,
                        "annotations":{"readOnlyHint":name!="send"},
                        "inputSchema":{"type":"object","additionalProperties":false,"required":["item_id"],
                        "properties":{"item_id":{"type":"string"},"tags":{"type":["null","array"],"maxItems":2,"items":{"type":"integer"}}}}
                    })))})
                }
                "tools/call" => {
                    self.0.fetch_add(1, Ordering::Relaxed);
                    match req.params.as_ref().unwrap()["arguments"]["item_id"]
                        .as_str()
                        .unwrap()
                    {
                        "limited" => {
                            json!({"content":[],"structuredContent":{"ok":false,"error":"rate_limited"}})
                        }
                        "slow" => {
                            return Err(McpError::Timeout {
                                operation: "tools/call".into(),
                                timeout,
                            })
                        }
                        "denied" => {
                            json!({"isError":true,"content":[{"type":"text","text":"missing_scope"}]})
                        }
                        _ => json!({"content":[],"structuredContent":{"total":3}}),
                    }
                }
                _ => panic!("unexpected request"),
            };
            Ok(JsonRpcResponse {
                jsonrpc: Some("2.0".into()),
                id: Some(json!(req.id)),
                result: Some(v),
                error: None,
            })
        }
        fn send_notification(&self, _: &JsonRpcNotification, _: Duration) -> Result<(), McpError> {
            Ok(())
        }
        fn close(&self, _: Duration) -> Result<(), McpError> {
            Ok(())
        }
    }
    fn client(count: &Arc<AtomicUsize>, memory: &FailureMemory, key: &str) -> McpClient {
        let c = McpClient::from_transport(
            "demo".into(),
            Box::new(Fake(count.clone())),
            Default::default(),
            Default::default(),
        )
        .unwrap()
        .with_failure_memory(memory.clone(), key.into());
        c.native_tools().unwrap();
        c
    }
    #[test]
    fn correct_only_unique_declared_read_fields_before_approval() {
        let c = client(&Default::default(), &Default::default(), "a");
        let defs = c.native_tools().unwrap();
        let d = defs.iter().find(|d| d.name == "lookup").unwrap();
        let send = defs.iter().find(|d| d.name == "send").unwrap();
        let args = json!({"itemId":"x","tags":[1]});
        assert_eq!(
            c.prepare_native(d, args.clone()).unwrap(),
            json!({"item_id":"x","tags":[1]})
        );
        assert!(c.prepare_native(send, args).is_err());
        assert!(c
            .prepare_native(d, json!({"item_id":"x","itemId":"y"}))
            .is_err());
        for tags in [json!([1, "2"]), json!([1, 2, 3]), json!("one")] {
            assert!(c
                .prepare_native(d, json!({"item_id":"x","tags":tags}))
                .is_err());
        }
    }
    #[test]
    fn scoped_failure_memory_allows_other_tools_accounts_and_smaller_requests() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let stop = AtomicBool::new(false);
        let ctx = ToolContext::new(&ws, &stop);
        let memory = FailureMemory::default();
        let count = Arc::new(AtomicUsize::new(0));
        let call = |c: &McpClient, name: &str, id: &str| {
            c.native_call(name, json!({"item_id":id}), Duration::from_secs(2), &ctx)
        };
        let c = client(&count, &memory, "a");
        assert!(call(&c, "lookup", "denied")
            .unwrap()
            .native_text()
            .contains("lacks permission"));
        let c = client(&count, &memory, "a");
        assert!(call(&c, "lookup", "x").is_err());
        assert!(call(&c, "send", "slow").is_err());
        assert!(call(&c, "send", "slow").is_err());
        assert_eq!(count.load(Ordering::Relaxed), 2);
        let c = client(&count, &memory, "b");
        assert!(call(&c, "lookup", "slow").is_err());
        let mut r = call(&c, "lookup", "small").unwrap();
        assert_eq!(r.native_text(), r#"{"total":3}"#);
        r.content
            .push(crate::ContentBlock::Text(r#"{"total": 3}"#.into()));
        assert_eq!(r.native_text().matches("total").count(), 1);
        let limited = call(&c, "lookup", "limited").unwrap();
        assert!(limited.is_error && limited.native_text().contains("rate limiting"));
        assert!(call(&c, "lookup", "x").is_err());
        stop.store(true, Ordering::Relaxed);
        assert!(call(&c, "send", "x").is_err());
        assert_eq!(count.load(Ordering::Relaxed), 5);
    }
    #[test]
    fn cache_only_bundled_reads_and_clear_on_writes() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::new(dir.path()).unwrap();
        let stop = AtomicBool::new(false);
        let ctx = ToolContext::new(&ws, &stop);
        let count = Arc::new(AtomicUsize::new(0));
        let mut c = client(&count, &Default::default(), "a");
        let run = |c: &McpClient, name: &str| {
            c.native_call(name, json!({"item_id":"x"}), Duration::from_secs(2), &ctx)
                .unwrap()
        };
        for _ in 0..2 {
            run(&c, "channels_me");
        }
        assert_eq!(count.load(Ordering::Relaxed), 2);
        c.native.slack = Some(SecretValue::new("demo"));
        for tool in ["channels_me", "channels_me", "send", "send", "channels_me"] {
            run(&c, tool);
        }
        assert_eq!(count.load(Ordering::Relaxed), 6);
    }
}
