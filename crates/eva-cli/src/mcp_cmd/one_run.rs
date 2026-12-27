//! One run of the workbench for a connected program: what became of it, and a wait for that.

use std::time::{Duration, Instant};

use eva_control::{Api, LocalEva};
use eva_mcp::server::ServerToolResult;
use serde_json::{json, Map, Value};

use super::{is_safe_path_segment, EvaMcpServer};

/// Many programs give a tool one minute.
pub(super) const WAIT_MAX: u64 = 50;
/// What another program needs to go on. The run has much more for the screen.
const TOLD: [&str; 13] = [
    "id", "state", "state_label", "status", "stage", "repo", "branch", "profile", "harness", "verification", "plan", "needs", "cost_usd",
];

pub(super) fn show(server: &EvaMcpServer, args: &Value) -> ServerToolResult {
    let Some(id) = args["run_id"].as_str().map(str::trim).filter(|id| is_safe_path_segment(id)) else {
        return ServerToolResult::error_text("Give the run_id that eva_runs_start or eva_runs_list told.");
    };
    let until = Instant::now() + Duration::from_secs(args["wait_secs"].as_u64().unwrap_or(0).min(WAIT_MAX));
    // Eva gives other programs this list and no more.
    let path = "/api/runs?scope=all&limit=100";
    loop {
        let Ok((200, listed)) = LocalEva::new(&server.data_dir).call("GET", path, None) else {
            // It says what is wrong.
            return server.call_daemon("GET", path, None);
        };
        let Some(run) = listed["runs"].as_array().into_iter().flatten().find(|run| run["id"] == id) else {
            return ServerToolResult::error_text("There is no run with that id among the newest 100.");
        };
        if run["state"] != "running" || Instant::now() >= until {
            return ServerToolResult::json(&told(run)).map_or_else(|e| ServerToolResult::error_text(e.message), |told| server.materialize(told));
        }
        std::thread::sleep(Duration::from_secs(1).min(until.saturating_duration_since(Instant::now())));
    }
}

fn told(run: &Value) -> Value {
    let known = TOLD.iter().filter(|name| !run[**name].is_null()).map(|name| ((*name).to_string(), run[*name].clone()));
    json!({ "run": known.collect::<Map<_, _>>() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_gets_what_it_needs_to_go_on() {
        let run = json!({"id": "run-1", "state": "done", "branch": "wb/run-1", "timeline": [1, 2], "plan": null, "cost_usd": 0.02});
        assert_eq!(told(&run), json!({"run": {"id": "run-1", "state": "done", "branch": "wb/run-1", "cost_usd": 0.02}}));
    }
}
