//! Single-use subset of MCP. DSH needs the 2025 form elicitation protocol.
//! A tool response and a server question can share an ID. Check method first.
use super::{
    cause::Cause,
    desktop,
    process::{Device, Server},
    Action, Request, BROKEN, DENIED, UNEXPECTED, UNREADABLE,
};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

const PROTOCOL: &str = "2025-11-25";
const RUN: &str = "cua_run_code";
const TOOLS: [&str; 3] = ["cua_get_api_reference", "cua_reset", RUN];
const ALLOW: &str = "Allow for this session";
const MAX_LINE: u64 = 512 * 1024;
type Reply = Result<Value, Cause>;

impl Server {
    async fn send(&mut self, value: Value) -> Result<(), &'static str> {
        let line = format!("{value}\n");
        self.input
            .write_all(line.as_bytes())
            .await
            .map_err(|_| BROKEN)?;
        self.input.flush().await.map_err(|_| BROKEN)
    }

    async fn read(&mut self) -> Result<Value, &'static str> {
        let mut bytes = vec![];
        (&mut self.output)
            .take(MAX_LINE)
            .read_until(b'\n', &mut bytes)
            .await
            .map_err(|_| BROKEN)?;
        if bytes.last() != Some(&b'\n') {
            return Err(BROKEN);
        }
        let m: Value = serde_json::from_slice(&bytes).map_err(|_| BROKEN)?;
        if m["jsonrpc"] != "2.0" {
            return Err(BROKEN);
        }
        Ok(m)
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> Result<(), &'static str> {
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))
            .await
    }

    async fn response(
        &mut self,
        id: u64,
        request: Option<&Request<'_>>,
        device: &impl Device,
    ) -> Reply {
        let mut approved = false;
        for _ in 0..32 {
            let msg = self.read().await?;
            if let Some(method) = msg.get("method") {
                if msg.get("id").is_none()
                    && method
                        .as_str()
                        .is_some_and(|s| s.starts_with("notifications/"))
                {
                    if method == "notifications/cancelled" {
                        return Err(DENIED.into());
                    }
                    continue;
                }
                let req = &msg["id"];
                if !req.is_number() && !req.is_string() {
                    return Err(UNEXPECTED.into());
                }
                let expected = request.filter(|request| {
                    !approved
                        && method == "elicitation/create"
                        && msg.get("result").is_none()
                        && msg.get("error").is_none()
                        && matches_question(&request.target.names, &msg["params"])
                });
                let allow = if let Some(request) = expected {
                    // A cancellation, EOF or second request while reviewing
                    // closes the native question without approving anything.
                    tokio::select! {
                        biased;
                        _ = self.read() => return Err(DENIED.into()),
                        answer = device.confirm(request.action.on(&request.target.name)) => answer,
                    }
                } else {
                    false
                };
                let result = if allow {
                    json!({"action":"accept","content":{"decision":ALLOW}})
                } else {
                    json!({"action":"decline"})
                };
                self.send(json!({"jsonrpc":"2.0","id":req,"result":result}))
                    .await?;
                if !allow {
                    return Err(if expected.is_some() { DENIED } else { UNEXPECTED }.into());
                }
                approved = true;
                continue;
            }
            let app = request.map_or("", |request| request.action.parts().0);
            if msg["id"] == id && request.is_some() {
                if let Some(said) = msg["error"]["message"].as_str() {
                    return Err(Cause::of_program(said, app));
                }
            }
            if msg["id"] != id || msg.get("error").is_some() || !msg["result"].is_object() {
                return Err(if request.is_some() { UNREADABLE } else { BROKEN }.into());
            }
            if msg["result"]["isError"] == true {
                let said = msg["result"]["content"][0]["text"].as_str().unwrap_or_default();
                return Err(Cause::of_program(said, app));
            }
            if request.is_some() && !approved {
                return Err(UNEXPECTED.into());
            }
            return Ok(msg["result"].clone());
        }
        Err(BROKEN.into())
    }
}

// DSH 0.3.0-rc.2 issues exactly these two app consent forms. Never answer
// pointer prompts, future decision types, data collection or a different app.
fn matches_question(names: &[String], params: &Value) -> bool {
    let Some(message) = params["message"].as_str() else {
        return false;
    };
    let Some((question, detail)) = message.split_once("\n\n") else {
        return false;
    };
    let labels = match detail {
        "Once allowed, the agent can view and operate this app for this session." => json!([ALLOW,"Deny"]),
        "Once allowed, the agent can view and operate this app. You can manage app permissions anytime in plugin settings." =>
            json!([ALLOW,"Deny","Always allow","Always deny"]),
        _ => return false,
    };
    let asks_for = |name: &String| {
        question.eq_ignore_ascii_case(&format!(
            "Allow computer use to launch if needed, read, capture, and control {name}?"
        ))
    };
    names.iter().any(asks_for)
        && params["mode"] == "form"
        && params.get("url").is_none()
        && params["requestedSchema"]
            == json!({
                "type":"object", "required":["decision"], "properties":{
                    "decision":{"type":"string","title":"Decision","enum":labels}
                }
            })
}

fn program(request: &Request<'_>) -> Value {
    let label = request.action.parts().1;
    let target = json!(request.target.selector);
    let operation = match request.action {
        Action::Count(_) => "(await app.getWindows()).length",
        Action::Activate(_) => "Number((await app.activate()).dispatched)",
    };
    // Two constant operations. The checked app name or its folder is a JSON literal.
    // Only the count or dispatch bit leaves the provider.
    let code =
        format!("const app = await cua.getApp({target}); inspect('eva-result=' + {operation});");
    json!({"name":RUN, "arguments":{"code":code,"description":label,"timeoutMs":60_000}})
}

fn answer(action: Action<'_>, result: &Value) -> Reply {
    let Some(content) = result["content"].as_array() else {
        return Err(UNREADABLE.into());
    };
    let partial = match content.as_slice() {
        [_] => false,
        [_, note]
            if note["type"] == "text"
                && note["text"] == "File sandbox enforcement is partial on this host." =>
        {
            true
        }
        _ => return Err(UNREADABLE.into()),
    };
    if content[0]["type"] != "text" {
        return Err(UNREADABLE.into());
    }
    let text = content[0]["text"].as_str().ok_or(UNREADABLE)?;
    let value = text.trim().strip_prefix("eva-result=").ok_or(UNREADABLE)?;
    match action {
        Action::Count(_) => {
            let count = value.parse::<u32>().map_err(|_| UNREADABLE)?;
            Ok(json!({"ok":true,"windows":count,"partial_sandbox":partial}))
        }
        Action::Activate(_) if matches!(value, "0" | "1") => {
            Ok(json!({"ok":true,"dispatched":value=="1","partial_sandbox":partial}))
        }
        _ => Err(UNREADABLE.into()),
    }
}

async fn handshake(server: &mut Server, device: &impl Device) -> Result<(), Cause> {
    server
        .request(
            1,
            "initialize",
            json!({
                "protocolVersion":PROTOCOL, "capabilities":{"elicitation":{"form":{}}},
                "clientInfo":{"name":"Eva","version":env!("CARGO_PKG_VERSION")}
            }),
        )
        .await?;
    let init = server.response(1, None, device).await?;
    if init["protocolVersion"] != PROTOCOL
        || init["serverInfo"]["name"] != "dsh_cua"
        || init["serverInfo"]["version"] != desktop::VERSION
    {
        return Err(BROKEN.into());
    }
    server
        .send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
        .await?;
    server.request(2, "tools/list", json!({})).await?;
    let list = server.response(2, None, device).await?;
    let tools = list["tools"].as_array().ok_or(BROKEN)?;
    if tools.len() != TOOLS.len()
        || list.get("nextCursor").is_some()
        || !TOOLS
            .iter()
            .all(|name| tools.iter().any(|t| t["name"] == *name))
    {
        return Err(BROKEN.into());
    }
    Ok(())
}

pub(super) async fn exchange(
    server: &mut Server,
    request: Option<&Request<'_>>,
    device: &impl Device,
) -> Reply {
    timeout(Duration::from_secs(20), handshake(server, device))
        .await
        .map_err(|_| BROKEN)??;
    timeout(
        Duration::from_secs(if request.is_some() { 70 } else { 10 }),
        async {
            if let Some(request) = request {
                server.request(3, "tools/call", program(request)).await?;
                return answer(request.action, &server.response(3, Some(request), device).await?);
            }
            server
                .request(3, "tools/call", json!({"name":TOOLS[0], "arguments":{}}))
                .await?;
            let reference = server.response(3, None, device).await?;
            let text = reference["content"][0]["text"].as_str().ok_or(BROKEN)?;
            if !["getApp", "getWindows", "activate"]
                .iter()
                .all(|s| text.contains(s))
            {
                return Err(BROKEN.into());
            }
            Ok(json!({"ok":true,"tools":TOOLS}))
        },
    )
    .await
    .map_err(|_| "Computer Use timed out. Check the app before trying again.")?
}
