//! Stdio bridge for planning only. Do not construct an EvaMcpServer here.
//! The planner has no workspace, credentials, subprocesses or plugin store.
use super::*;

struct Planner;

pub(super) fn definition() -> McpToolDef {
    tool_def(
        "eva_work_plan",
        eva_kits::brief::DESCRIPTION,
        eva_kits::brief::schema(),
        true,
        false,
        false,
    )
}

pub(super) fn plan(args: Value) -> ServerToolResult {
    match eva_kits::brief::command(args) {
        Ok(command) => ServerToolResult::text(command),
        Err(message) => ServerToolResult::error_text(message),
    }
}

impl McpServerHandler for Planner {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: "eva-planner".into(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
        }
    }

    fn instructions(&self) -> Option<String> {
        Some(eva_kits::brief::DESCRIPTION.into())
    }

    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        Box::pin(std::future::ready(Ok(vec![definition()])))
    }

    fn call_tool(
        &self,
        name: String,
        args: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>> {
        Box::pin(std::future::ready(if name == "eva_work_plan" {
            Ok(plan(args))
        } else {
            Err(McpServerError::method_not_found(
                "Only eva_work_plan is available here.",
            ))
        }))
    }
}

pub(super) fn serve() -> io::Result<ExitCode> {
    serve_stdio(&Planner, io::stdin().lock(), io::stdout().lock()).map_err(io::Error::other)?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn planner_only_offers_drafts_and_cannot_access_eva() {
        let rpc = vec![
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"tester","version":"1"}}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"eva_work_plan","arguments":{"title":"Trial","jobs":[{"task":"Review the design","purpose":"Design"}]}}}),
            json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"eva_work_plan","arguments":{"title":"Trial","jobs":[{"task":"Anything","purpose":"Design","trust":"full"}]}}}),
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"eva_projects_list","arguments":{}}}),
            json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"eva_runs_start","arguments":{}}}),
        ];
        let input = rpc
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        let mut out = Vec::new();
        serve_stdio(&Planner, input.as_bytes(), &mut out).unwrap();
        let replies = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 6);
        let tools = &replies[1]["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0]["name"], "eva_work_plan");
        assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
        assert!(replies[2]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("/team "));
        assert_eq!(replies[3]["result"]["isError"], true);
        for reply in &replies[4..] {
            assert_eq!(reply["error"]["code"], -32601);
        }
    }
}
