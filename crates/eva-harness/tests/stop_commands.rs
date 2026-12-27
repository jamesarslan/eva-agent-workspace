//! In its own program, because it stops every command that Eva runs.
#![cfg(unix)]

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use eva_harness::tools::{stop_running_commands, RunCommandTool};
use eva_harness::{Tool, ToolContext, Workspace};
use serde_json::json;

#[test]
fn a_command_and_what_it_started_end_with_eva() {
    let dir = std::env::temp_dir().join(format!("eva-stop-commands-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("job.sh"), "(sleep 2; touch late) &\ntouch started\nsleep 20\n").unwrap();
    let workspace = Workspace::new(&dir).unwrap();
    let job = std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let context = ToolContext { command_timeout: Duration::from_secs(30), ..ToolContext::new(&workspace, &cancel) };
        RunCommandTool.run(json!({"program": "sh", "args": ["job.sh"]}), &context)
    });
    let started = Instant::now();
    while !dir.join("started").exists() {
        assert!(started.elapsed() < Duration::from_secs(10), "the command did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    stop_running_commands();
    assert!(job.join().unwrap().is_error && started.elapsed() < Duration::from_secs(10));
    std::thread::sleep(Duration::from_millis(2200));
    assert!(!dir.join("late").exists(), "a program went on after Eva stopped");
    std::fs::remove_dir_all(&dir).unwrap();
}
