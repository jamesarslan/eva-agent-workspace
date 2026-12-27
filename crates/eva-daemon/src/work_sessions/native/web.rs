//! Web reading and search in a Work session with Eva Native. "Ask for everything" asks before each
//! look-up. The other modes look things up alone.
use super::*;
use eva_harness::{Tool, ToolContext, ToolOutput};

impl LiveWorkSession {
    /// The lists of pages that earlier turns of this session ended with.
    pub(super) fn earlier_sources(&self) -> Vec<Value> {
        let read = || -> Option<Vec<Value>> {
            let conn = self.db.open_conn().ok()?;
            let mut lists = conn
                .prepare("SELECT payload_json FROM work_session_events WHERE session_id=?1 AND kind='status' AND payload_json LIKE '%\"state\":\"sources\"%'")
                .ok()?;
            let rows = lists.query_map([&self.id], |row| row.get::<_, String>(0)).ok()?;
            Some(rows.flatten().filter_map(|text| serde_json::from_str(&text).ok()).collect())
        };
        read().unwrap_or_default()
    }
}

struct WebTool {
    tool: Box<dyn Tool>,
    live: Arc<LiveWorkSession>,
    limit: Duration,
    cancel: Arc<AtomicBool>,
}

/// `online` is off for an agent that may not use the internet.
pub(super) fn tools(
    live: &Arc<LiveWorkSession>,
    cfg: &EvaConfig,
    online: bool,
    limit: Duration,
    cancel: &Arc<AtomicBool>,
    pages: &Arc<Pages>,
) -> Vec<Box<dyn Tool>> {
    let guard = |tool| {
        Box::new(WebTool { tool, live: Arc::clone(live), limit, cancel: Arc::clone(cancel) }) as Box<dyn Tool>
    };
    if !online {
        return Vec::new();
    }
    crate::web_search::watched_tools(cfg, &live.db, pages.observer()).into_iter().map(guard).collect()
}

impl Tool for WebTool {
    fn name(&self) -> &str {
        self.tool.name()
    }
    fn description(&self) -> &str {
        self.tool.description()
    }
    fn parameters_schema(&self) -> Value {
        self.tool.parameters_schema()
    }
    fn kind(&self) -> ToolKind {
        self.tool.kind()
    }
    fn summarize(&self, args: &Value) -> String {
        self.tool.summarize(args)
    }
    // Reading tools never reach the approval gate, so the question is asked here. The mode is read
    // for every call: it can become stricter while the session runs.
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        let request = ApprovalRequest {
            tool_name: self.name().into(),
            kind: self.kind(),
            summary: self.summarize(&args),
            arguments: args.clone(),
        };
        if let ApprovalDecision::Deny(why) = approve(&self.live, &request, self.limit, &self.cancel) {
            return ToolOutput::err(why.unwrap_or_else(|| CANCELLED.into()));
        }
        self.tool.run(args, ctx)
    }
}
