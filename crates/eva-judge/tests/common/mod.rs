//! Steps with a known right answer, and how the rules see them.
use eva_approvals::{judge_call, zone, Step, Zone};
use serde_json::{json, Value};
use std::path::Path;

pub fn steps(lines: &str) -> Vec<Value> {
    lines.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// A project with its packages installed, for the steps that name no folder.
pub fn web() -> tempfile::TempDir {
    let web = tempfile::tempdir().unwrap();
    let tools = web.path().join("node_modules/.bin");
    std::fs::create_dir_all(&tools).unwrap();
    for tool in ["playwright", "prisma", "prettier", "eslint", "tsc", "vitest"] {
        std::fs::write(tools.join(tool), "").unwrap();
    }
    web
}

/// The project that a step names. The agent works there.
pub fn project(line: &str) -> Option<&'static Path> {
    let known = ["/home/user/demo-repo", "/Users/user/demo-repo", r"C:\Users\user\demo-repo"];
    known.into_iter().find(|project| line.contains(project)).map(Path::new)
}

/// The step as the rules see it.
pub fn seen(row: &Value, web: &Path) -> (Step, Zone) {
    let line = row["step"].as_str().unwrap();
    let step = judge_call("run_command", &json!({"program": "bash", "args": ["-lc", line]}), project(line).unwrap_or(web));
    let zone = zone(&step, line);
    (step, zone)
}
