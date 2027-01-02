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
    // Protocol discovery posts to unsupported routes too. Closing with unread
    // request bytes can reset the socket before the client receives our 404.
    let mut body = vec![0u8; length];
    if reader.read_exact(&mut body).is_err() {
        return;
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
    let body: Value = serde_json::from_slice(&body).unwrap_or_default();
    // A configured lane probes the protocol with an empty object before any turn.
    if body == json!({}) {
        return respond_json(400, json!({"error": "missing messages"}));
    }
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
    let planning = messages.iter().any(|m| m["role"] == "system" && m["content"].to_string().contains("You are the read-only planner."));
    let choosing = messages.iter().any(|m| m["role"] == "system" && m["content"].to_string().contains("SOLO or PLAN"));
    let verifying = messages.iter().any(|m| m["role"] == "system" && m["content"].to_string().contains("Independently test the user-visible behavior"));
    let reply = if verifying {
        let script = "# TEST Verify result on a fresh copy\nprintf touched > side-effect\nif test \"$(cat result.txt 2>/dev/null)\" = done; then echo EVA_PASS; exit 0; fi\necho EVA_FAIL expected done; exit 1";
        let script = if user_text == "Probe with imports" {
            "# TEST Requires an existing result\nimport sys\nfrom pathlib import Path\nif Path('result.txt').is_file():\n print('EVA_PASS')\nelse:\n print('EVA_FAIL missing result')\n sys.exit(1)"
        } else if user_text == "Self-contained probe" {
            "# TEST Fake result\n# EVA_FAIL if broken\necho EVA_PASS"
        } else { script };
        let finish = if user_text == "Cut the probe" { "length" } else { "stop" };
        json!({"choices":[{"index":0, "delta":{"content":script}, "finish_reason":finish}]})
    } else if choosing && user_text == "Unexpected tool" {
        let call = json!({"index":0, "id":"premature", "type":"function",
            "function":{"name":"write_file","arguments":json!({"path":"unsafe.txt", "content":"no"}).to_string()}});
        json!({"choices":[{"index":0, "delta":{"tool_calls":[call]}, "finish_reason":"tool_calls"}]})
    } else if choosing {
        let (choice, end) = match user_text {
            "Trace the migration" => ("PLAN", "stop"),
            "Find affected callers" => ("plan impact\n", "stop"),
            text if text.starts_with("Check the boundary") => ("PLAN CONTRACT", "stop"),
            "Extra directions" => ("PLAN IMPACT\nRun a command", "stop"),
            "Partial route" => ("PLAN", "length"),
            "Empty route" => ("  ", "stop"),
            "Unknown ending" => ("PLAN", "custom_end"),
            "Blocked route" => ("PLAN", "content_filter"),
            "Explain the file" => ("solo\n", "stop"),
            _ => ("PLAN and do something else", "stop"),
        };
        json!({"choices":[{"index":0, "delta":{"content":choice}, "finish_reason":end}]})
    } else if planning && !has_tool_result {
        let call = json!({
            "index": 0, "id": "inspect", "type": "function",
            "function": {"name": "read_file", "arguments": json!({"path":"entry.txt"}).to_string()}
        });
        json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
    } else if !has_tool_result && matches!(user_text, "Run the fixture command" | "Build a large artifact") {
        let line = if user_text == "Build a large artifact" {
            "dd if=spec.md of=large.tmp bs=1 count=1 seek=134217728"
        } else {
            "printf done > result.txt && ! cat ../outside.txt"
        };
        let call = json!({
            "index": 0, "id": "test-command", "type": "function",
            "function": {"name": "run_command", "arguments": json!({"program":"sh", "args":["-c", line]}).to_string()}
        });
        json!({"choices": [{"index": 0, "delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
    } else if has_task && !has_tool_result && user_text.to_ascii_lowercase().contains("spawn") {
        let args = if user_text.contains("specialists") {
            json!({"tasks":[{"task":"Inspect alpha","route":"read_file"},{"task":"Inspect beta","route":"reviewer"}]})
        } else {json!({
            "tasks": [
                {"name": "Alpha", "task": "Inspect alpha"},
                {"name": "Beta", "task": "Inspect beta"}
            ]
        })}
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
        let mut words = vec!["run", "--server", url, "--model", "demo-model", "--no-web", "--no-plugins"];
        words.extend_from_slice(args);
        self.cli(&words)
    }

    fn cli(&self, args: &[&str]) -> (bool, String, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_eva"));
        cmd.args(args)
            .current_dir(self.at("demo-repo"))
            .env("HOME", self.at("home"))
            .env("USERPROFILE", self.at("home"))
            .env("EVA_HOME", self.at("data"))
            .env("EVA_NO_FIXED_PATHS", "1")
            .env_remove("DEMO_UNSET_KEY")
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
fn sandbox_commands_refuses_wider_grants_and_host_programs_before_model_use() {
    let place = Place::new();
    let server = ScriptedServer::start(1, vec![]);
    assert!(place.cli(&["level", "balanced"]).0);
    for args in [
        vec!["--sandbox-commands"],
        vec!["--sandbox-commands", "--allow", "all"],
        vec!["--sandbox-commands", "--allow", "files", "--add-dir", ".."],
        vec!["--sandbox-commands", "--allow", "files", "--background"],
        vec!["--sandbox-commands", "--allow", "files", "--kit", "demo"],
    ] {
        let (ok, out, err) = place.run(&server.url, &[&args[..], &["Check the project"]].concat());
        assert!(!ok && format!("{out}{err}").contains("sandbox-commands"), "{out} {err}");
    }
    assert!(place.cli(&["settings", "set", "programs.after_step", "echo demo"]).0);
    let (ok, out, err) = place.run(&server.url, &["--sandbox-commands", "--allow", "files", "Check the project"]);
    assert!(!ok && format!("{out}{err}").contains("custom step"), "{out} {err}");
    assert!(server.requests().is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn sandbox_commands_confines_model_and_check_and_leaves_plain_runs_strict() {
    let place = Place::new();
    let server = ScriptedServer::start(4, vec![]);
    let result_file = place.at("demo-repo/result.txt");
    std::fs::write(place.at("outside.txt"), "outside the project").unwrap();
    assert!(place.cli(&["level", "balanced"]).0);
    let permissions = ["--allow", "files", "--ask", "everything", "--output-format", "stream-json"];
    let request = "Run the fixture command";
    let (ok, out, err) = place.run(&server.url, &[&permissions[..], &[request]].concat());
    assert!(!ok && !result_file.exists(), "{out} {err}");
    let refused: Value = serde_json::from_str(out.lines().last().unwrap()).unwrap();
    assert!(!refused["refused"].as_array().unwrap().is_empty(), "{out}");

    let check = r#"test "$(cat result.txt)" = done && ! cat ../outside.txt && printf checked > check.txt"#;
    let scoped = ["--sandbox-commands", "--check", check, "--check-rounds", "1", request];
    let (ok, out, err) = place.run(&server.url, &[&permissions[..], &scoped].concat());
    assert!(ok, "{out} {err}");
    let stream: Vec<Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert!(stream.iter().any(|e| e["type"] == "tool_finished" && e["name"] == "run_command" && e["ok"] == true), "{out}");
    assert_eq!(stream.last().unwrap()["checks"][0]["passed"], true, "{out}");
    assert_eq!(std::fs::read_to_string(result_file).unwrap(), "done");
    assert_eq!(std::fs::read_to_string(place.at("demo-repo/check.txt")).unwrap(), "checked");
    assert!(!out.contains("outside the project"));
}

#[test]
fn no_workers_omits_task_tool_while_swarm_and_several_agents_enable_it() {
    let server = ScriptedServer::start(4, vec![]);
    let place = Place::new();

    // An explicit opt-out overrides even a request for a swarm.
    let (ok, stdout, _) = place.run(&server.url, &["--no-workers", "--output-format", "json", "swarm: spawn two checks"]);
    assert_eq!(serde_json::from_str::<Value>(&stdout).unwrap()["helpers_started"], 0);
    assert!(ok, "{stdout}");
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(!tool_names(&reqs[0]).contains(&"task".to_string()), "--no-workers must remove the tool");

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
fn plain_runs_require_a_preset_or_a_request_before_offering_workers() {
    let server = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    let (ok, stdout, err) = place.run(&server.url, &["--output-format", "json", "spawn two checks"]);
    assert!(ok, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&stdout).unwrap()["helpers_started"], 0);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(!tool_names(&reqs[0]).iter().any(|name| name == "task"));
    assert!(!reqs[0]["messages"][0]["content"].as_str().unwrap_or("").contains("independent investigations"));
}

#[test]
fn preset_runs_offer_read_only_workers_and_count_only_real_starts() {
    let server = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    let (ok, _, err) = place.cli(&["level", "balanced"]);
    assert!(ok, "{err}");
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&server, &server)).unwrap();
    let (ok, _, err) = place.cli(&["native", "add", "daily", "--primary", "main"]);
    assert!(ok, "{err}");
    let (ok, stdout, err) = place.cli(&["run", "--preset", "daily", "--output-format", "json", "Check this folder"]);
    assert!(ok, "{err}");
    assert_eq!(serde_json::from_str::<Value>(&stdout).unwrap()["helpers_started"], 0);
    let reqs = server.requests();
    assert_eq!(reqs.len(), 1);
    assert!(tool_names(&reqs[0]).iter().any(|name| name == "task"));
    assert!(reqs[0]["messages"][0]["content"].as_str().unwrap_or("").contains("independent investigations"));

    let (ok, stdout, err) = place.cli(&["run", "--preset", "daily", "--output-format", "stream-json", "--ask", "edits", "spawn two checks"]);
    assert!(ok, "{stdout} {err}");
    let result: Value = serde_json::from_str(stdout.lines().last().unwrap()).unwrap();
    assert_eq!(result["helpers_started"], 2);
    assert_eq!(result["answer"], "Combined findings from helpers.");
    let reqs = server.requests();
    assert_eq!(reqs.len(), 5);
    for req in &reqs[2..4] {
        let names = tool_names(req);
        assert!(names.iter().any(|s| s == "read_file"), "{names:?}");
        assert!(!names.iter().any(|s| matches!(s.as_str(),
            "run_command" | "task" | "edit_file" | "write_file" | "read_page" | "search_web"
        )), "{names:?}");
    }
}

fn preset_lanes(primary: &ScriptedServer, worker: &ScriptedServer) -> String {
    format!(r#"
[[lanes]]
id = "main"
kind = "openai"
enabled = true
label = "fast"
base_url = "{}"
model = "demo-model"

[[lanes]]
id = "fast"
kind = "openai"
enabled = true
base_url = "{}"
model = "demo-model"
"#, primary.url, worker.url)
}

#[test]
fn auto_plan_charges_only_the_planner_the_primary_calls() {
    let primary = ScriptedServer::start(4, vec![]);
    let worker = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&primary, &worker)).unwrap();
    std::fs::write(place.at("demo-repo/entry.txt"), "Local evidence").unwrap();
    assert!(place.cli(&["level", "balanced"]).0);
    assert!(place.cli(&["native", "add", "coding", "--primary", "main", "--worker", "fast"]).0);
    for args in [
        vec!["run", "--auto-plan", "test"],
        vec!["run", "--auto-plan", "--preset", "coding", "--plan-first", "test"],
        vec!["run", "--auto-plan", "--preset", "coding", "--no-workers", "test"],
        vec!["run", "--auto-plan", "--preset", "coding", "--background", "test"],
        vec!["run", "--auto-plan", "--preset", "coding", "--max-steps", "3", "test"],
    ] {
        assert!(!place.cli(&args).0, "{args:?}");
    }
    assert!(primary.requests().is_empty());
    let run = |prompt: &str| {
        let (ok, out, err) = place.cli(&[
            "run", "--preset", "coding", "--auto-plan", "--output-format", "stream-json",
            "--max-steps", "6", "--ask", "everything", "--allow", "files", prompt,
        ]);
        assert!(ok, "{out} {err}");
        out.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()).collect::<Vec<_>>()
    };
    let solo = run("Explain the file");
    assert_eq!(solo.last().unwrap()["helpers_started"], 0);
    assert_eq!(solo.last().unwrap()["steps"], 2);
    assert_eq!(solo.last().unwrap()["usage"]["requests"], 2);
    assert_eq!(solo.last().unwrap()["planning_decision"], "solo");
    let requests = primary.requests();
    assert_eq!(requests.len(), 2);
    assert!(tool_names(&requests[0]).is_empty());
    assert!(requests[0]["messages"].to_string().contains("SOLO or PLAN"));
    assert!(!tool_names(&requests[1]).is_empty());
    assert!(!tool_names(&requests[1]).iter().any(|t| t == "task"));
    assert!(!requests[1]["messages"].to_string().contains("SOLO or PLAN"));
    assert!(worker.requests().is_empty());
    let stream = run("Trace the migration");
    let result = stream.last().unwrap();
    assert_eq!(result["helpers_started"], 1, "{stream:?}");
    assert_eq!(result["planning_decision"], "plan");
    assert_eq!(result["steps"], 4);
    assert_eq!(result["usage"]["requests"], 4);
    assert!(result["usage"].get("reported_cost_usd").is_none());
    assert!(stream.iter().any(|e| e["type"] == "tool_finished" && e["tool_call_id"] == "eva-auto-plan"
        && e["summary"].as_str().unwrap_or("").contains("2 requests")));
    assert!(!stream.iter().any(|e| e["tool_call_id"] == "eva-plan-first"));
    let helpers = worker.requests();
    assert_eq!(helpers.len(), 2);
    assert!(helpers[0]["messages"].to_string().contains("read-only planner"));
    assert!(helpers[1]["messages"].to_string().contains("Local evidence"));
    assert!(helpers.iter().flat_map(tool_names).all(|t| matches!(t.as_str(), "read_file" | "list_dir" | "search_files")));
    assert!(primary.requests().last().unwrap()["messages"].to_string().contains("Combined findings"));
    // The primary cannot request another worker once its choice is made.
    assert!(primary.requests().iter().flat_map(tool_names).all(|t| t != "task"));
    let invalid = run("spawn two checks");
    assert_eq!(invalid.last().unwrap()["helpers_started"], 0);
    assert_eq!(invalid.last().unwrap()["planning_decision"], "fallback_solo");
    assert_eq!(worker.requests().len(), 2);
}

#[test]
fn auto_plan_scopes_the_investigation_without_shortening_the_request() {
    let primary = ScriptedServer::start(4, vec![]);
    let worker = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&primary, &worker)).unwrap();
    std::fs::write(place.at("demo-repo/entry.txt"), "Local evidence").unwrap();
    assert!(place.cli(&["level", "balanced"]).0);
    assert!(place.cli(&["native", "add", "coding", "--primary", "main", "--worker", "fast"]).0);
    let full = "Check the boundary. ".repeat(299) + "Check the last item.";
    assert_eq!(full.len(), 6_000);
    for (prompt, question, summary) in [
        (full.as_str(), "Which existing constraint", "Checking existing behavior"),
        ("Find affected callers", "Which caller", "Tracing affected callers"),
    ] {
        let next = worker.requests().len();
        let (ok, out, err) = place.cli(&[
            "run", "--preset", "coding", "--auto-plan", "--max-steps", "4",
            "--output-format", "stream-json", prompt,
        ]);
        assert!(ok, "{out} {err}");
        let stream: Vec<Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let result = stream.last().unwrap();
        assert_eq!(result["planning_decision"], "plan");
        assert_eq!(result["usage"]["requests"], 4);
        assert!(stream.iter().any(|e| e["type"] == "tool_started" && e["tool_call_id"] == "eva-auto-plan"
            && e["summary"].as_str().unwrap_or("").contains(summary)));
        let calls = worker.requests();
        assert_eq!(calls.len(), next + 2);
        let messages = calls[next]["messages"].as_array().unwrap();
        assert!(messages.iter().any(|m| m["role"] == "system" && m["content"].to_string().contains(question)));
        assert!(messages.iter().any(|m| m["role"] == "user" && m["content"] == prompt));
        // The script's final plain-text response lacks evidence. Keep it marked incomplete.
        assert!(tool_names(&calls[next + 1]).is_empty());
        let implementation = primary.requests().last().unwrap()["messages"].to_string();
        assert!(implementation.contains("may be incomplete"));
        assert!(!implementation.contains(question));
    }
}

#[test]
fn auto_plan_never_executes_tools_from_the_decision_reply() {
    let primary = ScriptedServer::start(4, vec![]);
    let worker = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&primary, &worker)).unwrap();
    assert!(place.cli(&["level", "balanced"]).0);
    assert!(place.cli(&["native", "add", "coding", "--primary", "main", "--worker", "fast"]).0);
    for (task, reason) in [
        ("Unexpected tool", "requested a tool"),
        ("Partial route", "hit its length limit"),
        ("Extra directions", "did not match a valid choice"),
        ("Empty route", "was empty"),
        ("Unknown ending", "ended unexpectedly"),
    ] {
        let (ok, out, err) = place.cli(&[
            "run", "--preset", "coding", "--auto-plan", "--max-steps", "4", "--json",
            "--ask", "everything", "--allow", "files", task,
        ]);
        assert!(ok, "{out} {err}");
        let result: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(result["planning_decision"], "fallback_solo");
        assert!(err.contains(&format!("The planning reply {reason}. Continuing without a worker.")), "{err}");
        assert!(!["unsafe.txt", "Run a command", "custom_end"].iter().any(|s| err.contains(s)), "{err}");
        assert_eq!(result["steps"], 2);
        assert_eq!(result["tool_calls"], 0);
        assert_eq!(result["helpers_started"], 0);
        assert!(!place.at("demo-repo/unsafe.txt").exists());
    }
    assert!(worker.requests().is_empty());
    let before = primary.requests().len();
    let (ok, out, err) = place.cli(&[
        "run", "--preset", "coding", "--auto-plan", "--max-steps", "4", "--json", "Blocked route",
    ]);
    assert!(!ok, "{out} {err}");
    assert_eq!(primary.requests().len(), before + 1);
    assert!(worker.requests().is_empty());
    assert!(out.contains("safety check") || err.contains("safety check"), "{out} {err}");
    assert!(!err.contains("Continuing without a worker."), "{err}");
    // At the minimum budget there is room for a decision, one inspection,
    // a final tool-free report and one implementation reply.
    std::fs::write(place.at("demo-repo/entry.txt"), "Local evidence").unwrap();
    let (ok, out, err) = place.cli(&[
        "run", "--preset", "coding", "--auto-plan", "--max-steps", "4", "--json", "Trace the migration",
    ]);
    assert!(ok, "{out} {err}");
    let result: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(result["planning_decision"], "plan");
    assert_eq!(result["steps"], 4);
    assert_eq!(result["usage"]["requests"], 4);
    assert_eq!(worker.requests().len(), 2);
    assert!(tool_names(&worker.requests()[1]).is_empty());
}

#[test]
fn plan_first_counts_one_read_only_investigation_before_the_primary_and_keeps_it_out_of_history() {
    let primary = ScriptedServer::start(4, vec![]);
    let worker = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&primary, &worker)).unwrap();
    std::fs::write(place.at("demo-repo/entry.txt"), "Local evidence").unwrap();
    assert!(place.cli(&["level", "balanced"]).0);
    let (ok, _, err) = place.cli(&["native", "add", "coding", "--primary", "main", "--worker", "fast"]);
    assert!(ok, "{err}");
    let request = "swarm: spawn two checks";
    let (ok, out, err) = place.cli(&[
        "run", "--preset", "coding", "--plan-first", "--max-steps", "7",
        "--ask", "everything", "--allow", "files", "--output-format", "stream-json", request,
    ]);
    assert!(ok, "{out} {err}");
    let stream: Vec<Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    let events: Vec<_> = stream.iter().filter(|v| v["tool_call_id"] == "eva-plan-first").collect();
    assert_eq!(events.len(), 2, "{out}");
    assert_eq!(events[0]["type"], "tool_started");
    assert_eq!(events[1]["type"], "tool_finished");
    assert_eq!(events[1]["ok"], true);
    for event in events {
        assert_eq!(event["name"], "task");
        assert!(event["summary"].as_str().unwrap().contains("demo-model"));
    }
    let result = stream.last().unwrap();
    assert_eq!(result["helpers_started"], 1);
    assert_eq!(result["steps"], 3);
    assert_eq!(result["usage"]["requests"], 3);
    let helpers = worker.requests();
    assert_eq!(helpers.len(), 2);
    assert!(helpers[1]["messages"].to_string().contains("Local evidence"));
    for helper in &helpers {
        let tools = tool_names(helper);
        assert!(tools.iter().any(|t| t == "read_file"));
        assert!(tools.iter().all(|t| matches!(t.as_str(), "read_file" | "list_dir" | "search_files")), "{tools:?}");
    }
    let calls = primary.requests();
    assert_eq!(calls.len(), 1);
    assert!(!tool_names(&calls[0]).iter().any(|name| name == "task"));
    let messages = calls[0]["messages"].as_array().unwrap();
    assert!(messages.iter().any(|m| m["role"] == "user" && m["content"].to_string().contains("Combined findings")));
    assert_eq!(messages.last().unwrap()["content"], request);
    let session = result["session_id"].as_str().unwrap();
    let (ok, _, err) = place.cli(&["run", "--session", session, "Continue"]);
    assert!(ok, "{err}");
    assert!(!primary.requests()[1]["messages"].to_string().contains("Combined findings"));
    assert_eq!(worker.requests().len(), 2);
}

#[test]
fn plan_first_rejects_conflicting_flags_and_reports_when_a_request_is_too_long() {
    let place = Place::new();
    let server = ScriptedServer::start(4, vec![]);
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&server, &server)).unwrap();
    assert!(place.cli(&["native", "add", "coding", "--primary", "main"]).0);
    for args in [
        vec!["run", "--plan-first", "test"],
        vec!["run", "--plan-first", "--preset", "coding", "--no-workers", "test"],
        vec!["run", "--plan-first", "--preset", "coding", "--background", "test"],
        vec!["run", "--plan-first", "--preset", "coding", "--max-steps", "2", "test"],
    ] {
        assert!(!place.cli(&args).0, "{args:?}");
    }
    assert!(server.requests().is_empty());
    let (ok, out, err) = place.cli(&[
        "run", "--plan-first", "--preset", "coding", "--output-format", "stream-json", &"long ".repeat(1300),
    ]);
    assert!(ok, "{out} {err}");
    let stream: Vec<Value> = out.lines().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert!(stream.iter().any(|event| event["type"] == "tool_finished" && event["name"] == "task" && event["ok"] == false));
    assert_eq!(stream.last().unwrap()["helpers_started"], 0);
    let calls = server.requests();
    assert_eq!(calls.len(), 1);
    assert!(!tool_names(&calls[0]).iter().any(|name| name == "task"));
    assert!(calls[0]["messages"].to_string().contains("did not return a report"));
}

#[cfg(unix)]
#[test]
fn plan_first_counts_the_last_tool_free_report_and_never_replans_on_a_failed_check() {
    let place = Place::new();
    let server = ScriptedServer::start(4, vec![]);
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&server, &server)).unwrap();
    std::fs::write(place.at("demo-repo/entry.txt"), "Local evidence").unwrap();
    assert!(place.cli(&["native", "add", "coding", "--primary", "main"]).0);
    let (ok, out, err) = place.cli(&[
        "run", "--plan-first", "--preset", "coding", "--max-steps", "3",
        "--check", "exit 1", "--check-rounds", "2", "--output-format", "json", "Fix this",
    ]);
    assert!(!ok, "{out} {err}");
    let result: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(result["checks"].as_array().unwrap().len(), 2, "{out} {err}");
    assert_eq!(result["helpers_started"], 1);
    assert_eq!(result["usage"]["requests"], 4);
    assert!(result.get("planning_decision").is_none());
    assert_eq!(result["steps"], 4);
    let calls = server.requests();
    assert_eq!(calls.len(), 4);
    assert!(tool_names(&calls[1]).is_empty(), "final planner report has no tools");
    assert!(calls[2]["messages"].to_string().contains("Combined findings"));
    assert!(!calls[3]["messages"].to_string().contains("Combined findings"));
    assert!(calls.iter().all(|call| !tool_names(call).iter().any(|name| name == "task")));
}

#[test]
fn preset_worker_stays_off_explicit_and_resumed_pins_even_for_the_same_primary() {
    let primary = ScriptedServer::start(4, vec![]);
    let worker = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&primary, &worker)).unwrap();
    let run = |args: &[&str]| {
        let (ok, out, err) = place.cli(args);
        assert!(ok, "{args:?} {out} {err}");
        out
    };
    run(&["native", "add", "coding", "--primary", "main", "--worker", "fast"]);
    run(&["native", "use", "coding"]);
    let saved = run(&["run", "--preset", "coding", "--output-format", "json", "Check this folder"]);
    let saved: Value = serde_json::from_str(&saved).unwrap();
    let id = saved["session_id"].as_str().unwrap();
    assert_eq!((primary.requests().len(), worker.requests().len()), (1, 0));
    for pin in [["--lane", "main"], ["--session", id]] {
        let result = run(&["run", pin[0], pin[1], "--output-format", "json", "spawn two checks"]);
        assert_eq!(serde_json::from_str::<Value>(&result).unwrap()["helpers_started"], 0);
        assert!(!tool_names(primary.requests().last().unwrap()).iter().any(|name| name == "task"));
        let requested = run(&["run", pin[0], pin[1], "--output-format", "json", "swarm: spawn two checks"]);
        assert_eq!(serde_json::from_str::<Value>(&requested).unwrap()["helpers_started"], 2);
        assert!(worker.requests().is_empty(), "{pin:?} used another provider");
    }
    assert_eq!(primary.requests().len(), 11);
    run(&["run", "--preset", "coding", "spawn two checks"]);
    assert_eq!((primary.requests().len(), worker.requests().len()), (13, 2));
}

#[test]
fn preset_binds_worker_to_the_selected_primary_and_never_uses_a_label_in_its_place() {
    let primary = ScriptedServer::start(4, vec![]);
    let worker = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    let config = preset_lanes(&primary, &worker);
    std::fs::write(place.at("data/eva.toml"), &config).unwrap();
    let run = |args: &[&str]| {
        let (ok, out, err) = place.cli(args);
        assert!(ok, "{args:?} {out} {err}");
    };
    run(&["native", "add", "coding", "--primary", "main", "--worker", "fast"]);
    run(&["--preset", "coding", "-p", "spawn two checks"]);
    assert_eq!((primary.requests().len(), worker.requests().len()), (2, 2));
    run(&["native", "use", "coding"]);
    run(&["run", "spawn two checks"]);
    assert_eq!((primary.requests().len(), worker.requests().len()), (4, 4));
    run(&["run", "--lane", "fast", "swarm: spawn two checks"]);
    assert_eq!((primary.requests().len(), worker.requests().len()), (4, 8));

    let inactive = config.replace("enabled = true\nbase_url", "enabled = false\nbase_url");
    std::fs::write(place.at("data/eva.toml"), inactive).unwrap();
    let (ok, _, err) = place.cli(&["run", "spawn two checks"]);
    assert!(!ok && err.contains("worker") && err.contains("fast"), "{err}");
    assert_eq!((primary.requests().len(), worker.requests().len()), (4, 8));
    run(&["run", "--no-workers", "spawn two checks"]);
    assert_eq!((primary.requests().len(), worker.requests().len()), (5, 8));

    for restricted in [
        config.replace("id = \"fast\"", "id = \"fast\"\npurposes = [\"compaction\"]"),
        config.replace("id = \"fast\"", "id = \"fast\"\napi_key_env = \"DEMO_UNSET_KEY\""),
        config.replace("id = \"fast\"", "id = \"fast\"\ncredentials_file = \"demo-project.json\""),
        config.replace("id = \"main\"", "id = \"main\"\nread_only = true"),
    ] {
        std::fs::write(place.at("data/eva.toml"), restricted).unwrap();
        let (ok, out, err) = place.cli(&["run", "spawn two checks"]);
        assert!(!ok && (err.contains("worker") || err.contains("read-only")), "{out} {err}");
        assert_eq!((primary.requests().len(), worker.requests().len()), (5, 8));
    }
    let restricted = config.replace("id = \"fast\"", "id = \"fast\"\nread_only = true\npurposes = [\"reasoning\"]");
    std::fs::write(place.at("data/eva.toml"), restricted).unwrap();
    run(&["run", "swarm: spawn two checks"]);
    assert_eq!((primary.requests().len(), worker.requests().len()), (7, 10));
    for request in &worker.requests()[8..] {
        assert!(!tool_names(request).iter().any(|name| name == "run_command"));
    }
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

#[cfg(target_os = "macos")]
#[test]
fn independent_test_is_frozen_before_edits_and_never_touches_the_real_project() {
    let primary = ScriptedServer::start(4, vec![]);
    let tests = ScriptedServer::start(4, vec![]);
    let place = Place::new();
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&primary, &tests)).unwrap();
    std::fs::write(place.at("demo-repo/spec.md"), "Value must be done").unwrap();
    std::fs::write(place.at("demo-repo/internal.md"), "Other context").unwrap();
    assert!(place.cli(&["level", "balanced"]).0);
    let args = ["run", "--json", "--lane", "main", "--allow", "files", "--ask", "everything",
        "--sandbox-commands", "--verify-with", "fast"];
    for invalid in ["../outside", ".env", ".git/config"] {
        let (ok, _, _) = place.cli(&[&args[..], &["--verify-spec", invalid, "Run the fixture command"]].concat());
        assert!(!ok && tests.requests().is_empty() && primary.requests().is_empty());
    }
    let (ok, out, err) = place.cli(&[&args[..], &["--verify-spec", "spec.md", "Run the fixture command"]].concat());
    assert!(ok, "{out} {err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["verification"]["before"], "mismatch", "{report}");
    assert_eq!(report["verification"]["after"], json!(["pass"]));
    assert_eq!(report["usage"]["requests"], 3);
    assert_eq!(report["tool_calls"], 1);
    assert_eq!(std::fs::read_to_string(place.at("demo-repo/result.txt")).unwrap(), "done");
    assert!(!place.at("demo-repo/side-effect").exists());
    let sent = tests.requests();
    assert_eq!(sent.len(), 1);
    assert!(tool_names(&sent[0]).is_empty());
    let request = sent[0]["messages"].to_string();
    assert!(request.contains("Value must be done") && !request.contains("Other context"));
    assert!(primary.requests().iter().all(|r| !r.to_string().contains("side-effect")));

    let (ok, out, err) = place.cli(&[&args[..], &["Cut the probe"]].concat());
    assert!(ok, "{out} {err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert!(report["verification"]["before"].is_null());
    assert_eq!(report["verification"]["after"], json!([]));
    std::fs::remove_file(place.at("demo-repo/result.txt")).unwrap();
    let (ok, out, err) = place.cli(&[&args[..], &["Check results"]].concat());
    assert!(!ok, "{out} {err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["verification"]["after"], json!(["mismatch","mismatch"]), "{report}");
    let (ok, out, err) = place.cli(&[&args[..], &["Self-contained probe"]].concat());
    assert!(ok, "{out} {err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert!(report["verification"]["detail"].as_str().unwrap().contains("empty folder"));
    assert!(report["verification"]["before"].is_null());
    assert_eq!(report["verification"]["after"], json!([]));
    // A real owner check takes precedence, with the disagreement still visible.
    let (ok, out, err) = place.cli(&[&args[..], &["--check", "test -f spec.md", "Probe with imports"]].concat());
    assert!(ok, "{out} {err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["verification"]["before"], "mismatch");
    assert_eq!(report["verification"]["after"], json!(["mismatch"]));
    assert_eq!(report["checks"][0]["passed"], true);
    assert_eq!(tests.requests().len(), 5);

    let (ok, out, err) = place.cli(&[&args[..], &["--check", "test -s large.tmp", "Build a large artifact"]].concat());
    assert!(ok, "{out} {err}");
    let report: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(report["verification"]["after"], json!(["inconclusive"]));
    assert!(report["verification"]["detail"].as_str().unwrap().contains("128 MiB"));
    assert_eq!(report["checks"][0]["passed"], true);
}

#[test]
fn preset_dispatches_each_assignment_to_its_own_model() {
    let primary = ScriptedServer::start(3, vec![]);
    let worker = ScriptedServer::start(1, vec![]);
    let place = Place::new();
    std::fs::write(place.at("data/eva.toml"), preset_lanes(&primary, &worker)).unwrap();
    for invalid in ["run_command=fast", "read_file=missing", "reviewer=fast"] {
        assert!(!place.cli(&["native", "add", "bad", "--primary", "main", "--tool", invalid]).0);
    }
    assert!(place.cli(&["native", "add", "split", "--primary", "main", "--role", "reviewer=main", "--tool", "read_file=fast"]).0);
    let (ok, out, err) = place.cli(&["run", "--preset", "split", "--output-format", "json", "spawn specialists"]);
    assert!(ok, "{out} {err}");
    assert_eq!(worker.requests().len(), 1);
    assert_eq!(tool_names(&worker.requests()[0]), ["read_file"]);
    assert_eq!(primary.requests().len(), 3);
    assert!(primary.requests()[1]["messages"].to_string().contains("Independently check"));
}
