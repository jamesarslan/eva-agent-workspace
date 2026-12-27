//! An OMP that keeps all its own tools: helpers, plans, images, commands and a copy.
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::{env, fs};

use super::work_tools::{is_19_8_7, Peer};

fn emit(line: &str) {
    println!("{line}");
}

/// End a turn with the frames of the version this peer stands for.
fn settle(id: &str) {
    emit(r#"{"type":"message_update","messageId":"m","assistantMessageEvent":{"type":"text_delta","delta":"Sample answer"}}"#);
    emit(r#"{"type":"agent_end","isTerminal":true}"#);
    if is_19_8_7() {
        confirm(id);
    }
}

fn confirm(id: &str) {
    emit(&format!(r#"{{"type":"prompt_result","id":"{id}","agentInvoked":true,"status":"completed","sessionSettled":true}}"#));
    emit(r#"{"type":"session_settled"}"#);
}

fn helper(status: &str) {
    emit(&format!(
        r#"{{"type":"subagent_lifecycle","payload":{{"id":"Reader","agent":"task","description":"Read the notes","status":"{status}","index":0}}}}"#
    ));
}

pub(super) fn peer(args: &[String]) {
    let option = |key| args.windows(2).find(|p| p[0] == key).map(|p| p[1].as_str());
    for flag in ["--tools", "--offline", "--no-extensions", "--no-skills", "--no-rules", "--append-system-prompt"] {
        assert!(!args.iter().any(|a| a == flag), "{flag}");
    }
    for skill in args.windows(2).filter(|p| p[0] == "--skill") {
        assert!(fs::read_to_string(Path::new(&skill[1]).join("SKILL.md")).unwrap().starts_with("---"));
    }
    let root = env::current_exe().unwrap().parent().unwrap().to_path_buf();
    fs::write(root.join("omp-args"), args.join("\n")).unwrap();
    let sid = option("--session-id").or(option("--resume")).unwrap();
    let record: PathBuf = root.join(format!("{sid}.jsonl"));
    let plan = record.with_extension("").join("local/plan.md");
    let mut planning = false;
    let mut late = None::<String>;
    let mut tools = Peer::default();
    emit(r#"{"type":"ready","supportedProtocolVersions":[1,2]}"#);
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let id = super::field(&line, "id").to_owned();
        let command = ["set_host_tools", "host_tool_result", "prompt"]
            .into_iter()
            .find(|name| line.contains(&format!(r#""type":"{name}""#)))
            .unwrap_or_else(|| super::field(&line, "type"));
        let respond = |good: bool, key: &str, data: &str| emit(&format!(
            r#"{{"type":"response","command":"{command}","id":"{id}","success":{good},"{key}":{data}}}"#
        ));
        let reply = |data: &str| respond(true, "data", data);
        let message = if command == "prompt" { super::field(&line, "message") } else { "" };
        if command == "prompt" {
            if let Some(previous) = late.take() {
                confirm(&previous);
            }
        }
        match (command, message) {
            ("prompt", "Late") => {
                assert!(is_19_8_7());
                reply("{}");
                emit(r#"{"type":"agent_start"}"#);
                emit(r#"{"type":"agent_end","isTerminal":true}"#);
                late = Some(id);
            }
            ("prompt", "/plan") => {
                planning = !planning;
                emit(r#"{"type":"command_output","text":"Plan mode on."}"#);
                reply(r#"{"agentInvoked":false}"#);
            }
            ("prompt", "Plan") => {
                fs::create_dir_all(plan.parent().unwrap()).unwrap();
                fs::write(&plan, "# The whole plan\n\nLast line").unwrap();
                reply("{}");
                emit(r#"{"type":"agent_start"}"#);
                emit(&format!(
                    r#"{{"type":"extension_ui_request","id":"plan1","method":"select","approval":true,"title":"Approve plan \"notes\" and start implementation?\n\n# The whole plan","options":["Approve and execute","Refine plan"],"planFilePath":"{}"}}"#,
                    plan.display().to_string().replace('\\', "\\\\")
                ));
            }
            ("extension_ui_response", _) if id == "plan1" => {
                planning = !line.contains("Approve and execute");
                settle(&id);
            }
            ("prompt", "Look") => {
                assert!(line.contains(r#""images":[{"data":"iVBORw0KGgo=","mimeType":"image/png","type":"image"}]"#), "{line}");
                reply("{}");
                emit(r#"{"type":"agent_start"}"#);
                settle(&id);
            }
            // OMP goes on by itself when a helper that worked in the background is done.
            ("prompt", "Later") => {
                reply("{}");
                emit(r#"{"type":"agent_start"}"#);
                settle(&id);
                tools.dispatch("prompt", "", |_| {});
            }
            ("prompt", "Helpers") => {
                reply("{}");
                emit(r#"{"type":"agent_start"}"#);
                helper("started");
            }
            ("get_subagent_messages", _) => reply(
                r#"{"sessionFile":"/home/user/r.jsonl","fromByte":0,"nextByte":64,"reset":false,"entries":[],"messages":[{"role":"user","content":"Read the notes"},{"role":"assistant","content":[{"type":"toolCall","name":"read","arguments":{"path":"notes.md"}}]}]}"#,
            ),
            ("steer_subagent", _) if line.contains(r#""subagentId":"Reader""#) => reply("null"),
            ("steer_subagent", _) => respond(false, "error", r#""Subagent not running: Other""#),
            ("cancel_subagent", _) => {
                reply(r#"{"cancelled":true}"#);
                helper("aborted");
                settle(&id);
            }
            ("compact", _) => {
                if is_19_8_7() {
                    emit(r#"{"type":"manual_compaction_start"}"#);
                    emit(r#"{"type":"manual_compaction_end","aborted":false,"result":{"summary":"private","tokensBefore":5000}}"#);
                }
                reply(r#"{"summary":"private","tokensBefore":5000}"#);
            }
            ("get_available_commands", _) => reply(
                r#"{"commands":[{"name":"plan","source":"builtin","description":"Plan first"},{"name":"share","source":"builtin"},{"name":"skill:notes","source":"skill"}]}"#,
            ),
            ("export_html", _) => {
                fs::write(super::field(&line, "outputPath"), "<!doctype html>page").unwrap();
                reply("{}");
            }
            ("negotiate_protocol", _) => reply(r#"{"protocolVersion":2}"#),
            ("get_subagents", _) => reply(r#"{"subagents":[]}"#),
            ("get_session_stats", _) => reply(super::STATS),
            ("get_available_models", _) => reply(r#"{"models":[{"provider":"openai-codex","id":"basic"}]}"#),
            ("get_state", _) => {
                let model = if root.join("different-model").exists() { "different" } else { "basic" };
                reply(&format!(
                    r#"{{"sessionId":"{sid}","sessionFile":"{}","messageCount":2,"planModeEnabled":{planning},"model":{{"provider":"openai-codex","id":"{model}","input":["text","image"]}},"thinkingLevel":"high"}}"#,
                    record.display().to_string().replace('\\', "\\\\")
                ));
            }
            ("set_event_filter" | "set_ask_dialog" | "set_subagent_subscription", _) => reply("{}"),
            _ if tools.dispatch(command, &line, reply) => {}
            ("prompt", _) => {
                reply("{}");
                emit(r#"{"type":"agent_start"}"#);
                settle(&id);
            }
            _ => panic!("unexpected command for all of OMP: {command}"),
        }
    }
}
