//! An agent for the tests that speaks the protocol. It is this test program itself, started once more
//! by a small script, as npm starts its programs: the real one is a child of what Eva started. So the
//! same tests run on every system, and nothing has to be installed.
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Value};

const HOW: &str = "EVA_STAND_IN";
const PLACE: &str = "EVA_STAND_IN_PLACE";

/// Write the start script. `how` is `works`, `signed-out`, `silent`, `stubborn` or `forgets`.
pub(crate) fn program(place: &Path, how: &str) -> PathBuf {
    std::fs::create_dir_all(place).unwrap();
    let me = std::env::current_exe().unwrap();
    let words = "--ignored --exact acp_agents::stand_in::speaks --nocapture --test-threads=1";
    if cfg!(windows) {
        let file = place.join("agent.cmd");
        std::fs::write(&file, format!("@echo off\r\nset {HOW}={how}\r\nset {PLACE}={}\r\n\"{}\" {words}\r\n", place.display(), me.display())).unwrap();
        file
    } else {
        let file = place.join("agent");
        let script = format!("#!/bin/sh\n{HOW}={how} {PLACE}='{}' '{}' {words}\n", place.display(), me.display());
        #[cfg(unix)]
        {
            // A concurrent test can fork while this file is open and keep it busy at launch.
            crate::omp_subagent::write_exec_script(&file, &script);
            std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        }
        #[cfg(not(unix))]
        std::fs::write(&file, script).unwrap();
        file
    }
}

/// The messages that the agent got, in their order.
pub(crate) fn heard(place: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(place.join("heard.log")).unwrap_or_default();
    text.lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

pub(crate) fn heard_of(place: &Path, method: &str) -> Vec<Value> { heard(place).into_iter().filter(|frame| frame["method"] == method).collect() }

/// The values of its environment that matter here.
pub(crate) fn environment(place: &Path) -> Value { serde_json::from_slice(&std::fs::read(place.join("environment.json")).unwrap()).unwrap() }

/// Whether the agent itself, and not only its script, runs.
pub(crate) fn runs(place: &Path) -> bool {
    let beat = || std::fs::read_to_string(place.join("beat")).unwrap_or_default();
    let first = beat();
    std::thread::sleep(Duration::from_millis(400));
    first != beat()
}

fn say(frame: Value) {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{frame}").unwrap();
    out.flush().unwrap();
}

fn update(said: Value) { say(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "talk-1", "update": said}})); }

fn ask(id: Value, call: &str, command: &str) {
    update(json!({"sessionUpdate": "tool_call", "toolCallId": call, "title": "Look around", "kind": "execute", "status": "pending", "rawInput": {"cwd": "."}}));
    update(json!({"sessionUpdate": "tool_call_update", "toolCallId": call, "status": "pending", "rawInput": {"command": command}}));
    say(json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {
        "sessionId": "talk-1", "toolCall": {"toolCallId": call},
        "options": [{"optionId": "always", "kind": "allow_always", "name": "Always"}, {"optionId": "yes", "kind": "allow_once", "name": "Yes"}, {"optionId": "no", "kind": "reject_once", "name": "No"}],
    }}));
}

fn done(call: &str, yes: bool) {
    update(json!({"sessionUpdate": "tool_call_update", "toolCallId": call, "status": if yes { "completed" } else { "failed" }, "content": [{"type": "content", "content": {"type": "text", "text": "the result"}}]}));
}

#[test]
#[ignore = "the agent of the other tests, which they start"]
fn speaks() {
    let (Ok(how), Ok(place)) = (std::env::var(HOW), std::env::var(PLACE).map(PathBuf::from)) else { return };
    let beat = place.join("beat");
    std::thread::spawn(move || for n in 0u32.. {
        let _ = std::fs::write(&beat, n.to_string());
        std::thread::sleep(Duration::from_millis(50));
    });
    let known = ["QWEN_CODE_SAFE_MODE", "EVA_API_BEARER_TOKEN", "EVA_WORK_LEVEL", eva_worklevel::STARTED_BY_EVA_ENV];
    std::fs::write(place.join("environment.json"), json!(known.map(|name| (name, std::env::var(name).ok())).into_iter().collect::<std::collections::BTreeMap<_, _>>()).to_string()).unwrap();
    println!("\nA note that is no message.");
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(place.join("heard.log")).unwrap();
    let (mut model, mut mode) = ("small".to_string(), "auto".to_string());
    let mut turn = Value::Null;
    let mut open = 0;
    let options = |model: &str, mode: &str| json!([
        {"id": "m", "category": "model", "type": "select", "currentValue": model, "options": [{"value": "small", "name": "Small"}, {"value": "maker/big", "name": "Big"}]},
        {"id": "w", "category": "mode", "type": "select", "currentValue": mode, "options": [{"value": "plan", "name": "Plan"}, {"value": "default", "name": "Default"}, {"value": "auto", "name": "Auto"}, {"value": "approve", "name": "Approve"}]},
    ]);
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        writeln!(log, "{line}").unwrap();
        let frame: Value = serde_json::from_str(&line).unwrap();
        let answer = |result: Value| say(json!({"jsonrpc": "2.0", "id": frame["id"], "result": result}));
        let end = |turn: &Value, why: &str| say(json!({"jsonrpc": "2.0", "id": turn, "result": {"stopReason": why}}));
        match frame["method"].as_str() {
            _ if how == "silent" => {}
            Some("initialize") => answer(json!({"protocolVersion": 1, "agentInfo": {"name": "stand-in", "version": "1.2.3"},
                "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"close": {}}}, "authMethods": [{"id": "x", "name": "Sign in"}]})),
            Some("session/new") if how == "signed-out" => say(json!({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32000, "message": "Authentication required"}})),
            Some("session/load") if how == "forgets" => say(json!({"jsonrpc": "2.0", "id": frame["id"], "error": {"code": -32602, "message": "No such session"}})),
            Some("session/new") => answer(json!({"sessionId": "talk-1", "configOptions": options(&model, &mode)})),
            Some("session/load") => {
                update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "an old answer"}}));
                answer(json!({"configOptions": options(&model, &mode)}));
            }
            Some("session/set_config_option") => {
                let to = frame["params"]["value"].as_str().unwrap().to_string();
                if frame["params"]["configId"] == "m" { model = to } else { mode = to }
                answer(json!({"configOptions": options(&model, &mode)}));
            }
            Some("session/close") => answer(json!({})),
            Some("session/cancel") if how == "stubborn" => {}
            Some("session/cancel") => end(&std::mem::take(&mut turn), "cancelled"),
            Some("session/prompt") => {
                turn = frame["id"].clone();
                let text = frame["params"]["prompt"][0]["text"].as_str().unwrap();
                let wants = |word: &str| text.trim_end().ends_with(word);
                if wants("run it") {
                    open = 1;
                    // The same number as the message has: each side counts its own.
                    ask(turn.clone(), "c1", "mkdir made");
                } else if wants("run two") {
                    open = 2;
                    ask(json!("a"), "c1", "mkdir made");
                    ask(json!(1), "c2", "mkdir more");
                } else if wants("take it back") {
                    ask(json!(7), "c1", "mkdir made");
                    std::thread::sleep(Duration::from_millis(600));
                    say(json!({"jsonrpc": "2.0", "method": "$/cancel_request", "params": {"requestId": 7}}));
                    std::thread::sleep(Duration::from_millis(300));
                    end(&turn, "end_turn");
                } else if wants("ask me") {
                    open = 1;
                    say(json!({"jsonrpc": "2.0", "id": "form", "method": "elicitation/create", "params": {"sessionId": "talk-1", "mode": "form", "message": "Which one?",
                        "requestedSchema": {"type": "object", "properties": {"colour": {"type": "string", "enum": ["red", "blue"]}}, "required": ["colour"]}}}));
                } else if wants("break down") {
                    eprintln!("the disk is full");
                    std::process::exit(3);
                } else {
                    update(json!({"sessionUpdate": "plan", "entries": [{"content": "Say hello", "status": "completed", "priority": "medium"}]}));
                    // One line in two parts, and a letter that is cut in the middle.
                    let line = json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "talk-1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Grüezi"}}}}).to_string() + "\n";
                    let cut = line.find('ü').unwrap() + 1;
                    let mut out = std::io::stdout().lock();
                    out.write_all(&line.as_bytes()[..cut]).unwrap();
                    out.flush().unwrap();
                    std::thread::sleep(Duration::from_millis(120));
                    out.write_all(&line.as_bytes()[cut..]).unwrap();
                    drop(out);
                    update(json!({"sessionUpdate": "usage_update", "used": 500, "size": 1000, "cost": {"amount": 0.25, "currency": "USD"}}));
                    end(&turn, "end_turn");
                    // Some send their last words late.
                    std::thread::sleep(Duration::from_millis(50));
                    update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": " mitenand"}}));
                }
            }
            None => {
                let outcome = &frame["result"]["outcome"];
                if how == "stubborn" || outcome["outcome"] == "cancelled" || turn.is_null() { continue; }
                let yes = outcome["optionId"] == "yes";
                match frame["id"].as_str() {
                    Some("form") => update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": frame["result"].to_string()}})),
                    other => {
                        let (call, folder) = if frame["id"] == 1 && other.is_none() && open == 2 || frame["id"] == 1 { ("c2", "more") } else { ("c1", "made") };
                        if yes { std::fs::create_dir(folder).unwrap(); }
                        done(call, yes);
                    }
                }
                open -= 1;
                if open == 0 { end(&turn, "end_turn"); }
            }
            _ => {}
        }
    }
    // It does not end by itself, like a program that forgot a helper. Eva has to end it.
    std::thread::sleep(Duration::from_secs(60));
}
