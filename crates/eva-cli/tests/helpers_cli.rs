//! End-to-end tests for helpers and per-message directives (`swarm`, `several agents`,
//! `ultrathink`) in `eva run` and folder chat, against a made-up local model server.

mod common;

use common::run_eva_cmd;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;

struct ScriptedServer {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl ScriptedServer {
    fn start(places: usize, levels: Vec<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let kept = Arc::clone(&kept);
                let levels = levels.clone();
                thread::spawn(move || serve(stream, places, &levels, &kept));
            }
        });
        Self { url, requests }
    }

    fn requests(&self) -> Vec<Value> {
        self.requests.lock().unwrap().clone()
    }
}

fn serve(mut stream: TcpStream, places: usize, levels: &[&str], requests: &Mutex<Vec<Value>>) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let (mut first, mut line, mut length) = (String::new(), String::new(), 0usize);
    let _ = reader.read_line(&mut first);
    while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
        if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = n.trim().parse().unwrap_or(0);
        }
        line.clear();
    }
    let mut respond_json = |status: u16, value: Value| {
        let text = value.to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 {status} OK\r\nServer: llama.cpp\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
    };
    if first.starts_with("GET /v1/models ") {
        return respond_json(
            200,
            json!({"object": "list", "data": [{"id": "demo-model", "object": "model", "max_model_len": 65536}]}),
        );
    }
    if first.starts_with("GET /props ") {
        let mut props = json!({
            "total_slots": places,
            "default_generation_settings": {"n_ctx": 65536}
        });
        if !levels.is_empty() {
            props["chat_template"] = json!("{{ reasoning_effort }}");
            props["chat_template_caps"] = json!({
                "supports_reasoning_effort": true,
                "reasoning_effort_levels": levels
            });
        }
        return respond_json(200, props);
    }
    if !first.starts_with("POST /v1/chat/completions ") {
        return respond_json(404, json!({}));
    }
    let mut body = vec![0u8; length];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    requests.lock().unwrap().push(body.clone());

    let messages = body["messages"].as_array().cloned().unwrap_or_default();
    let tools: Vec<&str> = body["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["function"]["name"].as_str())
        .collect();
    let has_task = tools.contains(&"task");
    let has_tool_result = messages.iter().any(|m| m["role"] == "tool");
    let user_text = messages
        .iter()
        .rfind(|m| m["role"] == "user")
        .and_then(|m| m["content"].as_str())
        .unwrap_or("");

    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nServer: llama.cpp\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
    );
    let reply = if has_task && !has_tool_result && user_text.to_ascii_lowercase().contains("spawn") {
        let args = json!({
            "tasks": [
                {"name": "Alpha", "task": "Inspect alpha"},
                {"name": "Beta", "task": "Inspect beta"}
            ]
        })
        .to_string();
        let call = json!({"index": 0, "id": "call_task", "type": "function", "function": {"name": "task", "arguments": args}});
        json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
    } else if has_tool_result {
        json!({"choices": [{"index": 0, "delta": {"content": "Combined findings from helpers."}, "finish_reason": "stop"}]})
    } else {
        json!({"choices": [{"index": 0, "delta": {"content": format!("Reply: {user_text}")}, "finish_reason": "stop"}]})
    };
    let usage = json!({"choices": [], "usage": {"prompt_tokens": 100, "completion_tokens": 30, "total_tokens": 130}});
    let _ = write!(stream, "data: {reply}\n\ndata: {usage}\n\ndata: [DONE]\n\n");
}

struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["demo-repo", "home", "data"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        Self { dir }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn run(&self, url: &str, args: &[&str]) -> (bool, String, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
        cmd.args(["run", "--server", url, "--model", "demo-model", "--no-web", "--no-plugins"])
            .args(args)
            .current_dir(self.at("demo-repo"))
            .env("HOME", self.at("home"))
            .env("USERPROFILE", self.at("home"))
            .env("EVA_HOME", self.at("data"))
            .env("EVA_NO_FIXED_PATHS", "1")
            .env_remove("EVA_STARTED_BY_EVA");
        let out = run_eva_cmd(&mut cmd);
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }
}

fn tool_names(req: &Value) -> Vec<String> {
    req["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn plain_eva_run_omits_task_tool_while_swarm_and_several_agents_enable_it() {
    let server = ScriptedServer::start(4, vec![]);
    let place = Place::new();

    // Plain run: no `task` tool offered.
    let (ok, stdout, _) = place.run(&server.url, &["Check this folder"]);
    assert!(ok, "{stdout}");
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(!tool_names(&reqs[0]).contains(&"task".to_string()), "plain eva run stays light");

    // `swarm` run: offers `task`, prints swarm notice, runs helpers, combines answer.
    let (ok, stdout, stderr) = place.run(&server.url, &["swarm: spawn two checks"]);
    assert!(ok, "stdout={stdout}\nstderr={stderr}");
    assert!(stdout.contains("Combined findings from helpers."), "{stdout}");
    assert!(
        stderr.contains("Swarm: up to 4 helpers work on this message."),
        "expected swarm notice on screen: {stderr}"
    );
    let reqs = server.requests();
    // 1 plain + 1 main (task call) + 2 helpers + 1 main (final) = 5 requests.
    assert_eq!(reqs.len(), 5, "expected 5 requests total, got {}", reqs.len());
    assert!(tool_names(&reqs[1]).contains(&"task".to_string()));
    let sys = reqs[1]["messages"][0]["content"].as_str().unwrap_or("");
    assert!(sys.contains("Split the work into independent parts"), "{sys}");

    // "several agents" also offers `task`.
    let (ok, _, _) = place.run(&server.url, &["Use several agents to check"]);
    assert!(ok);
    let reqs = server.requests();
    assert!(tool_names(reqs.last().unwrap()).contains(&"task".to_string()));
}

#[test]
fn ultrathink_uses_deepest_level_for_main_agent_only_not_helpers() {
    let server = ScriptedServer::start(4, vec!["low", "medium", "high"]);
    let place = Place::new();

    let (ok, stdout, stderr) = place.run(
        &server.url,
        &["--thinking", "low", "swarm and ULTRATHINK: spawn checks"],
    );
    assert!(ok, "stdout={stdout}\nstderr={stderr}");
    assert!(
        stderr.contains("Swarm and ultrathink: up to 4 helpers, thinking at high for this message."),
        "{stderr}"
    );

    let reqs = server.requests();
    let main_reqs: Vec<&Value> = reqs.iter().filter(|r| tool_names(r).contains(&"task".to_string())).collect();
    let helper_reqs: Vec<&Value> = reqs.iter().filter(|r| !tool_names(r).contains(&"task".to_string())).collect();
    assert_eq!(main_reqs.len(), 2, "main called task and then wrote final answer");
    assert_eq!(helper_reqs.len(), 2, "2 helpers ran");

    for r in &main_reqs {
        assert_eq!(r["reasoning_effort"], "high", "main agent uses deepest level for ultrathink: {r}");
    }
    for r in &helper_reqs {
        assert_eq!(r["reasoning_effort"], "low", "helpers keep conversation level, never ultrathink: {r}");
    }
}
