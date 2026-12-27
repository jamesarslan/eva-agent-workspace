//! Native RPC and stdio MCP peer for OMP Work. Only accepts a synthetic
//! Kubernetes account in the test's own temporary folder.
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

const NAME: &str = "eva_kubernetes_1__list_pods";

/// OMP 19.8.7 refuses host tools named `mcp__` and reports todo changes in a frame of their own.
/// 19.8.6 does neither. The newer one also stands for an OMP with one more role. Everything else
/// the host sees is the same in both.
pub(super) fn is_19_8_7() -> bool {
    Path::new("omp-19.8.7").exists()
}

fn numeric_id<'a>(line: &'a str, key: &str) -> &'a str {
    line.split_once(&format!(r#""{key}":"#))
        .unwrap()
        .1
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap()
}

pub fn serve(args: &[String]) {
    assert_eq!(args[1..4], ["mcp", "serve", "--plugins-only"]);
    let dir = PathBuf::from(env::var_os("EVA_HOME").unwrap());
    super::assert_same_dir(
        dir.parent().unwrap(),
        env::current_exe().unwrap().parent().unwrap(),
    );
    assert_eq!(
        args[4],
        fs::read_to_string(dir.join("test-account")).unwrap()
    );
    assert!(env::var_os("OPENAI_API_KEY").is_none());
    assert!(env::var_os("OPENROUTER_API_KEY").is_none());
    let mut deferred = None;
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let method = super::field(&line, "method");
        if method == "notifications/cancelled" {
            // Return the stale result only after the actual cancellation,
            // regardless of the relative speed of the two processes.
            let id = deferred.take().expect("expected a pending call");
            assert_eq!(numeric_id(&line, "requestId"), id);
            assert_eq!(super::field(&line, "reason"), "cancelled by caller");
            println!(
                r#"{{"jsonrpc":"2.0","id":{id},"result":{{"content":[{{"type":"text","text":"late-cancelled-result"}}]}}}}"#
            );
            io::stdout().flush().unwrap();
            fs::write(dir.join("fixture-cancelled"), id).unwrap();
            continue;
        }
        if method.starts_with("notifications/") {
            continue;
        }
        let id = numeric_id(&line, "id");
        let result = match method {
            "initialize" => {
                r#"{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"1"}}"#
            }
            "tools/list" => {
                r#"{"tools":[{"name":"list_pods","description":"List synthetic pods","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","properties":{"namespace":{"type":"string"}}}},{"name":"delete_pod","annotations":{"readOnlyHint":false},"inputSchema":{"type":"object","properties":{}}},{"name":"report_issue","inputSchema":{"type":"object","properties":{}}}]}"#
            }
            "tools/call" => {
                assert_eq!(super::field(&line, "name"), "list_pods");
                assert_eq!(super::field(&line, "namespace"), "default");
                let mut file = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("fixture-calls"))
                    .unwrap();
                writeln!(file, "list_pods").unwrap();
                if dir.join("defer").exists() {
                    assert!(deferred.replace(id.to_owned()).is_none());
                    continue;
                }
                r#"{"content":[{"type":"text","text":"disposable-pod-result"}],"isError":false}"#
            }
            _ => panic!("only the synthetic server may be contacted"),
        };
        println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
    }
}

#[derive(Default)]
pub(super) struct Peer {
    installed: bool,
    serial: usize,
}

impl Peer {
    fn end(&self, error: bool) {
        let n = self.serial;
        println!(
            r#"{{"type":"tool_execution_end","toolName":"{NAME}","toolCallId":"c{n}","result":{{"content":"disposable-pod-result"}},"isError":{error}}}"#
        );
        println!(
            r#"{{"type":"message_update","messageId":"m{n}","assistantMessageEvent":{{"type":"text_delta","delta":"Sample answer"}}}}"#
        );
        println!(r#"{{"type":"agent_end","isTerminal":true}}"#);
    }
    pub(super) fn consume(
        &mut self,
        command: &str,
        line: &str,
        config: &str,
        reply: impl Fn(&str),
    ) -> bool {
        if command == "set_host_tools" {
            assert!(config.contains(&format!("    {NAME}: prompt\n")));
        }
        self.dispatch(command, line, reply)
    }

    pub(super) fn dispatch(&mut self, command: &str, line: &str, reply: impl Fn(&str)) -> bool {
        if command == "set_host_tools" {
            if is_19_8_7() && line.contains(r#""name":"mcp__"#) {
                let id = super::field(line, "id");
                println!(
                    r#"{{"type":"response","command":"{command}","id":"{id}","success":false,"error":"RPC host tool uses the \"mcp__\" prefix, which is reserved for MCP tools"}}"#
                );
                return true;
            }
            assert!(line.contains(NAME));
            assert!(!line.contains("delete_pod") && !line.contains("report_issue"));
            let extra = if Path::new("extra-tool").exists() {
                ",\"report_issue\""
            } else {
                ""
            };
            reply(&format!(r#"{{"toolNames":["{NAME}"{extra}]}}"#));
            self.installed = true;
            return true;
        }
        if !self.installed {
            return false;
        }
        if command == "prompt" {
            self.serial += 1;
            reply("{}");
            let n = self.serial;
            println!(r#"{{"type":"agent_start"}}"#);
            // Both versions announce the model without naming it.
            println!(r#"{{"type":"model_changed"}}"#);
            if is_19_8_7() {
                println!(
                    r#"{{"type":"todo_updated","phases":[{{"name":"Look","tasks":[{{"content":"List pods","status":"in_progress"}}]}}]}}"#
                );
            }
            println!(
                r#"{{"type":"tool_execution_start","toolName":"{NAME}","toolCallId":"c{n}","args":{{"namespace":"default"}}}}"#
            );
            if Path::new("unapproved").exists() {
                println!(
                    r#"{{"type":"host_tool_call","id":"h{n}","toolName":"{NAME}","toolCallId":"c{n}","arguments":{{"namespace":"default"}}}}"#
                );
                return true;
            }
            let call = if Path::new("unmatched").exists() { "other" } else { "c" };
            println!(
                r#"{{"type":"extension_ui_request","method":"select","id":"a{n}","title":"Allow tool: {NAME}\nArguments:\n{{\n  \"namespace\": \"default\"\n}}","options":["Approve","Deny"],"approval":true,"toolCallId":"{call}{n}"}}"#
            );
            return true;
        }
        let n = self.serial;
        match command {
            "extension_ui_response" if line.contains("\"Approve\"") => {
                let args = if Path::new("changed-args").exists() {
                    "other"
                } else {
                    "default"
                };
                println!(
                    r#"{{"type":"host_tool_call","id":"h{n}","toolName":"{NAME}","toolCallId":"c{n}","arguments":{{"namespace":"{args}"}}}}"#
                );
            }
            "extension_ui_response" => self.end(true),
            "host_tool_result" => {
                assert_eq!(super::field(line, "id"), format!("h{n}"));
                if line.contains(r#""isError":true"#) {
                    assert!(!line.contains("disposable-pod-result"));
                    self.end(true);
                    return true;
                }
                assert!(line.contains("disposable-pod-result"));
                self.end(false);
            }
            "abort" => {
                reply("{}");
                println!(r#"{{"type":"host_tool_cancel","id":"cancel","targetId":"h{n}"}}"#);
                self.end(true);
            }
            _ => return false,
        }
        true
    }
}

pub(super) fn preset_peer(args: &[String]) {
    let option = |key| args.windows(2).find(|p| p[0] == key).unwrap()[1].as_str();
    assert_eq!(option("--model"), "openai-codex/basic:high");
    assert_eq!(option("--approval-mode"), "always-ask");
    if !args.iter().any(|a| a == "--no-tools") {
        return super::work_full::peer(args);
    }
    assert_eq!(option("--tools"), "read,write,edit");
    for flag in ["--offline", "--no-extensions", "--no-tools", "--no-skills", "--no-rules"] {
        assert!(args.iter().any(|a| a == flag));
    }
    let mut peer = Peer::default();
    println!(r#"{{"type":"ready","supportedProtocolVersions":[1,2]}}"#);
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let id = super::field(&line, "id");
        let command = if line.contains(r#""type":"set_host_tools""#) {
            "set_host_tools"
        } else if line.contains(r#""type":"host_tool_result""#) {
            "host_tool_result"
        } else {
            super::field(&line, "type")
        };
        let reply = |data: &str| println!(
            r#"{{"type":"response","command":"{command}","id":"{id}","success":true,"data":{data}}}"#
        );
        if peer.dispatch(command, &line, reply) { continue; }
        match command {
            "negotiate_protocol" => reply(r#"{"protocolVersion":2}"#),
            "get_subagents" => reply(r#"{"subagents":[]}"#),
            "get_session_stats" => reply(super::STATS),
            "get_state" => {
                let model = if Path::new("different-model").exists() { "different" } else { "basic" };
                reply(&format!(r#"{{"sessionId":"fixture","model":{{"provider":"openai-codex","id":"{model}"}},"thinkingLevel":"high"}}"#));
            }
            "get_available_models" => reply(r#"{"models":[{"provider":"openai-codex","id":"basic"},{"provider":"openrouter","id":"demo/new:free"}]}"#),
            "set_event_filter" | "set_ask_dialog" | "set_subagent_subscription" => reply("{}"),
            _ => panic!("unexpected preset command: {command}"),
        }
    }
}
