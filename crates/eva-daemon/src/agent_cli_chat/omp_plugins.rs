//! Inject individual Eva accounts into one ACP session. Neither the global nor
//! the project OMP configuration is changed. The stdio child resolves its own
//! account and checks live tool permissions, so ACP never needs a plugin secret.

use super::{CliStreamParser, DeltaSink, Progress};
use crate::config::PluginSelection;
use eva_plugins::{PluginStore, UnavailableVault};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

const FAILED: &str = "OMP could not finish this plugin session. Test the shared accounts in Plugins and check that OMP supports ACP.";
const CLI_MISSING: &str =
    "OMP Chat needs the Eva CLI installed beside eva-d to use the tools shared in Plugins.";

/// Print mode and ACP both lack Work's approval loop. In particular, declining
/// an ACP file read can make OMP read the file itself. Disable native tools at
/// launch, before the first prompt. Only session/new can add Eva's MCP tools.
pub(super) fn chat_args(mode: &[&str]) -> Vec<String> {
    let mut args = mode.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
    args.extend([
        "--no-title", "--no-prewalk", "--no-tools", "--no-extensions",
        "--no-lsp", "--no-skills", "--no-rules", "--no-context-files",
    ].map(str::to_owned));
    args
}

pub(super) struct Access {
    pub policy: PluginSelection,
    pub read_only: bool,
}

impl Access {
    fn servers(&self, data_dir: &Path, cli: &Path) -> Result<Vec<Value>, String> {
        if matches!(self.policy, PluginSelection::None)
            || !data_dir.join(eva_plugins::STORE_FILE).is_file()
        {
            return Ok(Vec::new());
        }
        let accounts = PluginStore::with_default_catalog(data_dir, UnavailableVault)
            .and_then(|store| store.omp_chat_accounts())
            .map_err(|_| {
                "Eva could not read OMP sharing settings. Check the accounts in Plugins."
            })?;
        let mut servers = Vec::new();
        for account in accounts {
            if !self.policy.allows_account(&account.id) {
                continue;
            }
            if !cli.is_absolute() || !cli.is_file() || !data_dir.is_absolute() {
                return Err(CLI_MISSING.into());
            }
            let mut args = vec!["mcp", "serve", "--plugins-only", account.id.as_str()];
            if self.read_only {
                args.push("--read-only");
            }
            // OMP can reuse a cached catalogue for the same command and env,
            // even with shared processes off. Eva's helper must discover its
            // own live tools before accepting a call. Keep server names stable
            // for OMP policies, and make this launch distinct without a secret.
            let mut env = vec![
                json!({"name":"EVA_HOME", "value":data_dir.to_str().ok_or(FAILED)?}),
                json!({"name":"EVA_OMP_CHAT_RUN", "value":uuid::Uuid::new_v4().simple().to_string()}),
            ];
            if let Some((name, value)) = eva_plugins::vendor_cli::helper_profile(&account.service) {
                env.push(json!({"name":name, "value":value}));
            }
            // Isolated model profiles have no package launchers on their own
            // PATH. Only the exact Eva helper gets the host's absolute entries.
            if let Some(paths) = std::env::var_os("PATH") {
                if let Ok(path) =
                    std::env::join_paths(std::env::split_paths(&paths).filter(|p| p.is_absolute()))
                {
                    if let Some(value) = path.to_str() {
                        env.push(json!({"name":"PATH", "value":value}));
                    }
                }
            }
            servers.push(json!({
                "name":format!("eva_{}_{}", account.service.replace('-', "_"), account.id),
                "command":cli.to_str().ok_or(CLI_MISSING)?, "args":args, "env":env
            }));
        }
        Ok(servers)
    }
}

pub(super) struct Session {
    pub(super) expected_model: Option<String>,
    directory: PathBuf,
    servers: Vec<Value>,
    cwd: String,
    phase: u8,
    id: String,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

impl Session {
    pub fn prepare(
        access: &Access,
        data_dir: &Path,
        cwd: &Path,
        argv: &mut Vec<String>,
    ) -> Result<Option<Self>, String> {
        let cli = std::env::current_exe()
            .map_err(|_| CLI_MISSING)?
            .with_file_name(format!("eva{}", std::env::consts::EXE_SUFFIX));
        let servers = access.servers(data_dir, &cli)?;
        if servers.is_empty() {
            return Ok(None);
        }
        Self::with_servers(servers, cwd, argv).map(Some)
    }

    fn with_servers(
        servers: Vec<Value>,
        cwd: &Path,
        argv: &mut Vec<String>,
    ) -> Result<Self, String> {
        let cwd = cwd.to_str().ok_or(FAILED)?.to_owned();
        let directory =
            std::env::temp_dir().join(format!("eva-omp-{}", uuid::Uuid::new_v4().simple()));
        let builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        let mut builder = builder;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&directory).map_err(|_| FAILED)?;
        let session = Self {
            expected_model: None,
            directory,
            servers,
            cwd,
            phase: 1,
            id: String::new(),
        };
        // A shared MCP process can cache yesterday's permissions. Wait for
        // discovery before the first prompt, including cold package starts.
        // This temporary overlay never contains endpoints, accounts or keys.
        let overlay = session.directory.join("plugins.yml");
        std::fs::write(
            &overlay,
            "mcp:\n  shared: false\n  enableProjectConfig: false\n  startupTimeoutMs: 0\n",
        )
        .map_err(|_| FAILED)?;
        // OMP's print mode cannot take session-local MCP servers. The model
        // profile, if selected, is already pinned on Command, outside argv.
        *argv = chat_args(&[
            "--mode", "acp",
            "--session-dir", session.directory.to_str().ok_or(FAILED)?,
            "--config", overlay.to_str().ok_or(FAILED)?,
        ]);
        Ok(session)
    }

    pub fn start(&self, stdin: &mut impl Write) -> Result<(), String> {
        send(
            stdin,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":1,"clientCapabilities":{}}}),
        )
    }

    pub fn feed(
        &mut self,
        frame: &Value,
        stdin: &mut impl Write,
        prompt: &str,
        parser: &mut CliStreamParser,
        progress: Progress,
        on_delta: DeltaSink<'_>,
    ) -> Result<(), String> {
        if self.phase == 4 {
            return Ok(());
        }
        if let Some(method) = frame["method"].as_str() {
            if let Some(id) = frame.get("id") {
                // A saved Eva permission is never permission to approve an
                // additional vendor prompt, access client files or run a command.
                let reply = if method == "session/request_permission" {
                    json!({"jsonrpc":"2.0","id":id,"result":{"outcome":{"outcome":"cancelled"}}})
                } else {
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Unsupported client request"}})
                };
                return send(stdin, reply);
            }
            if method == "session/update"
                && self.phase == 3
                && frame["params"]["sessionId"] == self.id
            {
                update(&frame["params"]["update"], parser, progress, on_delta);
            }
            return Ok(());
        }
        if frame.get("error").is_some() || frame["id"] != self.phase {
            return Err(FAILED.into());
        }
        let result = &frame["result"];
        match self.phase {
            1 if result["protocolVersion"] == 1 => {
                self.phase = 2;
                send(
                    stdin,
                    json!({"jsonrpc":"2.0","id":2,"method":"session/new",
                    "params":{"cwd":self.cwd, "mcpServers":self.servers}}),
                )
            }
            2 => {
                if let Some(expected) = &self.expected_model {
                    let options = result["configOptions"].as_array();
                    let reported = options.and_then(|items| items.iter().find(|item|
                        item["id"] == "model" || item["category"] == "model"
                    )).and_then(|item| item["currentValue"].as_str())
                        .or_else(|| result["models"]["currentModelId"].as_str());
                    if reported != Some(expected.as_str()) {
                        return Err("OMP could not confirm the selected model. No prompt was sent.".into());
                    }
                }
                self.id = result["sessionId"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(FAILED)?
                    .to_owned();
                self.phase = 3;
                send(
                    stdin,
                    json!({"jsonrpc":"2.0","id":3,"method":"session/prompt",
                    "params":{"sessionId":self.id,"prompt":[{"type":"text","text":prompt}]}}),
                )
            }
            3 if result["stopReason"] == "end_turn" => {
                self.phase = 4;
                parser.saw_terminal_event = true;
                Ok(())
            }
            _ => Err(FAILED.into()),
        }
    }
}

fn send(stdin: &mut impl Write, message: Value) -> Result<(), String> {
    writeln!(stdin, "{message}")
        .and_then(|_| stdin.flush())
        .map_err(|_| FAILED.into())
}

fn update(
    event: &Value,
    parser: &mut CliStreamParser,
    progress: Progress,
    on_delta: DeltaSink<'_>,
) {
    let name = event["name"].as_str().unwrap_or("tool");
    let key = event["toolCallId"].as_str().unwrap_or(name);
    match event["sessionUpdate"].as_str() {
        Some("agent_message_chunk") if event["content"]["type"] == "text" => {
            if let Some(chunk) = event["content"]["text"].as_str() {
                parser.emit_delta(chunk, on_delta);
            }
        }
        Some("agent_thought_chunk") => parser.emit_thinking(progress),
        Some("tool_call") => {
            parser.maybe_record_question(name, event.get("rawInput"));
            parser.start_tool(key.to_owned(), name.to_owned(), name.to_owned(), progress);
        }
        Some("tool_call_update")
            if matches!(event["status"].as_str(), Some("completed" | "failed")) =>
        {
            parser.record_tool_output(event.get("rawOutput"));
            parser.finish_tool(key, name, None, event["status"] == "failed", progress);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_cli_chat::CliAgentKind;

    #[test]
    fn plugin_chat_verifies_the_provider_before_sending_the_prompt() {
        for (report, matches) in [
            (json!({}), false),
            (json!({"configOptions":[{"id":"model","currentValue":"other/basic"}]}), false),
            (json!({"configOptions":[{"id":"model","currentValue":"sample/basic"}]}), true),
            (json!({"models":{"currentModelId":"sample/basic"}}), true),
        ] {
            let data = tempfile::tempdir().unwrap();
            let mut session = Session::with_servers(vec![], data.path(), &mut vec![]).unwrap();
            session.phase = 2;
            session.expected_model = Some("sample/basic".into());
            let mut out = Vec::new();
            let mut result = report;
            result["sessionId"] = json!("one");
            let mut parser = CliStreamParser::new(CliAgentKind::Omp);
            let sent = session.feed(
                &json!({"id":2,"result":result}), &mut out, "Draft", &mut parser,
                &|_, _, _| {}, &|_| {},
            );
            assert_eq!(sent.is_ok(), matches);
            assert_eq!(!out.is_empty(), matches);
        }
    }

    #[test]
    fn omp_plugins_select_exact_ids_and_decline_unrelated_prompts() {
        let data =
            std::env::temp_dir().join(format!("eva-plugins-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&data).unwrap();
        let store =
            PluginStore::with_default_catalog(&data, eva_plugins::MemoryVault::new()).unwrap();
        let add = |label| {
            store
                .save_unassigned_account(
                    "playwright",
                    label,
                    &Default::default(),
                    &Default::default(),
                )
                .unwrap()
                .id
        };
        let first = add("First");
        let other = add("Other");
        let access = Access {
            policy: PluginSelection::Accounts(vec![first.clone()]),
            read_only: true,
        };
        let cli = std::env::current_exe().unwrap();
        store
            .set_harness_enabled(&first, eva_plugins::Harness::Omp, true)
            .unwrap();
        let mut argv = vec!["-p".into()];
        assert!(Session::prepare(&access, &data, &data, &mut argv)
            .unwrap()
            .is_none());
        assert_eq!(argv, ["-p"]);
        for id in [&first, &other] {
            store.allow_tool(id, "inspect").unwrap();
            store.set_omp_chat_tools(id, &["inspect".into()]).unwrap();
        }
        let servers = access.servers(&data, &cli).unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(
            servers[0]["args"],
            json!(["mcp", "serve", "--plugins-only", first, "--read-only"])
        );
        assert!(servers[0]["env"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| matches!(v["name"].as_str(), Some("EVA_HOME" | "EVA_OMP_CHAT_RUN" | "PATH"))));
        let next = access.servers(&data, &cli).unwrap();
        assert_eq!(servers[0]["name"], next[0]["name"]);
        assert_eq!(servers[0]["args"], next[0]["args"]);
        let marker = |server: &Value| {
            server["env"].as_array().unwrap().iter()
                .find(|var| var["name"] == "EVA_OMP_CHAT_RUN").unwrap()["value"].clone()
        };
        assert_ne!(marker(&servers[0]), marker(&next[0]));
        let mut session = Session::with_servers(servers, &data, &mut argv).unwrap();
        assert_eq!(&argv[..3], ["--mode", "acp", "--session-dir"]);
        assert_eq!(&argv[6..], [
            "--no-title", "--no-prewalk", "--no-tools", "--no-extensions",
            "--no-lsp", "--no-skills", "--no-rules", "--no-context-files",
        ]);
        let overlay = std::fs::read_to_string(&argv[5]).unwrap();
        assert!(overlay.contains("shared: false") && overlay.contains("startupTimeoutMs: 0"));
        assert!(!overlay.contains(&first));
        let directory = session.directory.clone();
        let mut parser = CliStreamParser::new(CliAgentKind::Omp);
        let mut out = Vec::new();
        session.start(&mut out).unwrap();
        let mut feed = |frame| {
            session
                .feed(
                    &frame,
                    &mut out,
                    "Demo",
                    &mut parser,
                    &|_, _, _| {},
                    &|_| {},
                )
                .unwrap();
        };
        feed(json!({"id":1,"result":{"protocolVersion":1}}));
        feed(json!({"id":2,"result":{"sessionId":"one"}}));
        feed(
            json!({"method":"session/request_permission","id":9,"params":{"options":[{"optionId":"allow"}]}}),
        );
        feed(json!({"method":"fs/read_text_file","id":10,"params":{}}));
        let event = |id, update| json!({"method":"session/update","params":{"sessionId":id,"update":update}});
        let chunk =
            |s| json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":s}});
        feed(event("wrong", chunk("discard")));
        feed(event(
            "one",
            json!({"sessionUpdate":"tool_call","name":"inspect","toolCallId":"call"}),
        ));
        feed(event(
            "one",
            json!({"sessionUpdate":"tool_call_update","toolCallId":"call","status":"completed","rawOutput":{"content":[{"text":"demo"}]}}),
        ));
        feed(event("one", chunk("done")));
        feed(json!({"id":3,"result":{"stopReason":"end_turn"}}));
        assert_eq!(parser.answer, "done");
        assert_eq!(parser.tools_used[0].name, "inspect");
        assert_eq!(parser.tool_outputs, ["demo"]);
        assert!(parser.saw_terminal_event);
        let frames: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(frames[0]["method"], "initialize");
        assert_eq!(frames[1]["method"], "session/new");
        assert_eq!(frames[2]["params"]["prompt"][0]["text"], "Demo");
        assert_eq!(frames[3]["result"]["outcome"]["outcome"], "cancelled");
        assert_eq!(frames[4]["error"]["code"], -32601);
        drop(session);
        assert!(!directory.exists());
        std::fs::remove_dir_all(&data).unwrap();
    }
}
