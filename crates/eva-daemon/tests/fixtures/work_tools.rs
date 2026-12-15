//! Native RPC and stdio MCP peer for OMP Work. Only accepts a synthetic
//! Kubernetes account in the test's own temporary folder.
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

const NAME: &str = "mcp__kubernetes_1__list_pods";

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
            println!(
                r#"{{"type":"tool_execution_start","toolName":"{NAME}","toolCallId":"c{n}","args":{{"namespace":"default"}}}}"#
            );
            if Path::new("unapproved").exists() {
                println!(
                    r#"{{"type":"host_tool_call","id":"h{n}","toolName":"{NAME}","toolCallId":"c{n}","arguments":{{"namespace":"default"}}}}"#
                );
                return true;
            }
            println!(
                r#"{{"type":"extension_ui_request","method":"select","id":"a{n}","title":"Allow tool: {NAME}\nOrigin: MCP server tool\nArguments:\n{{\"namespace\":\"default\"}}","options":["Approve","Deny"]}}"#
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
