//! Standalone, std-only RPC peer for model_connections::tests::portable.
//! No vendor libraries or shell. Also serves the isolated MCP fixture.
#![forbid(unsafe_code)]
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

mod work_full;
mod work_tools;

const STATS: &str = r#"{"tokens":{"input":900,"output":40,"cacheRead":0},"cost":0.02,"contextUsage":{"tokens":1000,"contextWindow":4000,"percent":25}}"#;

// On Windows the OS can report a drive path while the scratch directory
// has a verbatim prefix. Both must resolve to the same existing directory.
fn assert_same_dir(actual: &Path, expected: &Path) {
    assert_eq!(
        actual.canonicalize().unwrap(),
        expected.canonicalize().unwrap()
    );
}

// Eva writes compact JSON. This fixture uses only unescaped ASCII fields.
fn field<'a>(line: &'a str, name: &str) -> &'a str {
    let (_, value) = line.split_once(&format!(r#""{name}":""#)).unwrap();
    value.split_once('"').unwrap().0
}

fn complete(base: &str, model: &str, messages: &str) {
    let (port, path) = base
        .strip_prefix("http://127.0.0.1:")
        .unwrap()
        .split_once('/')
        .unwrap();
    let addr = SocketAddr::from(([127, 0, 0, 1], port.parse::<u16>().unwrap()));
    let timeout = Duration::from_secs(8);
    let mut socket = TcpStream::connect_timeout(&addr, timeout).unwrap();
    socket.set_read_timeout(Some(timeout)).unwrap();
    socket.set_write_timeout(Some(timeout)).unwrap();
    let body = format!(r#"{{"model":"{model}","stream":true,"messages":[{messages}]}}"#);
    write!(
        socket,
        "POST /{path}/chat/completions HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    socket.take(65536).read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200 "));
    assert!(
        response.contains("Sample ") && response.contains("answer") && response.contains("[DONE]")
    );
}

fn main() {
    let args: Vec<_> = env::args().collect();
    if args.get(1).map(String::as_str) == Some("mcp") {
        return work_tools::serve(&args);
    }
    if args.ends_with(&["config", "list", "--json"].map(String::from)) {
        return println!("{{}}");
    }
    if args.windows(2).any(|p| p == ["--preset", "review"]) {
        return work_tools::preset_peer(&args);
    }
    // As OMP does: it starts beside a folder that nobody trusts, and then goes there.
    if let Some(place) = args.windows(2).find(|pair| pair[0] == "--cwd") {
        env::set_current_dir(&place[1]).unwrap();
    }
    let option = |name| args.windows(2).find(|a| a[0] == name).unwrap()[1].as_str();
    let pi = args.iter().any(|a| a == "--provider");
    let model_id = if pi {
        assert_eq!(option("--provider"), "eva-connection");
        option("--model")
    } else {
        option("--model").strip_prefix("eva-connection/").unwrap()
    };
    assert!(matches!(
        model_id,
        "openrouter/free" | "deepseek/deepseek-v4.1-flash-1214" | "demo/local"
    ));
    assert!(env::var_os("OPENROUTER_API_KEY").is_none());
    assert!(env::var_os("OPENAI_API_KEY").is_none());
    assert!(args.iter().any(|a| a == "--offline"));
    // Nobody trusted the folder that brings this file.
    if Path::new(".mcp.json").exists() {
        assert!(args.iter().any(|a| a == "--no-extensions"));
        assert!(fs::read_to_string(option("--config")).unwrap().contains(r#""enableProjectConfig":false"#));
    }

    let root = env::current_exe().unwrap().canonicalize().unwrap();
    let root = root.parent().unwrap();
    let home = PathBuf::from(env::var_os("HOME").unwrap());
    assert!(home.starts_with(root));
    assert_eq!(
        env::var_os("USERPROFILE").as_deref(),
        Some(home.as_os_str())
    );
    if pi {
        for flag in [
            "--no-tools",
            "--no-mcp",
            "--no-context-files",
            "--no-extensions",
            "--no-session",
            "--no-skills",
            "--no-approve",
            "--no-prompt-templates",
            "--no-themes",
        ] {
            assert!(args.iter().any(|s| s == flag), "{flag}");
        }
        assert!(!args
            .iter()
            .any(|a| a.contains("ChatQuestion") || a.contains("127.0.0.1")));
        assert!(env::var_os("EVA_HOME").is_none());
        assert_eq!(env::var("PI_OFFLINE").unwrap(), "1");
        assert_same_dir(&env::current_dir().unwrap(), &home.join("workspace"));
        let agent = home.join("agent");
        assert_eq!(Path::new(option("--agent-dir")), agent);
        assert_eq!(
            env::var_os("PI_CODING_AGENT_DIR").as_deref(),
            Some(agent.as_os_str())
        );
        let models = fs::read_to_string(agent.join("models.json")).unwrap();
        assert_eq!(field(&models, "id"), model_id);
        assert_eq!(field(&models, "apiKey"), "local-placeholder");
        let mut input = String::new();
        io::stdin().read_to_string(&mut input).unwrap();
        assert!(input.contains("ChatQuestion"));
        assert!(!input.contains("Eva MCP endpoint") && !input.contains("Workspace: "));
        let model = if input.contains("MismatchQuestion") {
            "wrong-model"
        } else {
            model_id
        };
        if !input.contains("PretendQuestion") {
            let text = input
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n")
                .replace('\r', "\\r")
                .replace('\t', "\\t");
            complete(
                field(&models, "baseUrl"),
                model,
                &format!(r#"{{"role":"user","content":"{text}"}}"#),
            );
        }
        let model = if input.contains("SwitchedQuestion") {
            "wrong-model"
        } else {
            model
        };
        println!(
            r#"{{"type":"message_update","assistantMessageEvent":{{"type":"text_delta","delta":"Sample answer"}}}}"#
        );
        println!(
            r#"{{"type":"agent_end","messages":[{{"role":"assistant","model":"{model}","provider":"eva-connection"}}]}}"#
        );
        return;
    }
    let profile = home.join(".omp/agent");
    assert_eq!(
        env::var_os("PI_CODING_AGENT_DIR").as_deref(),
        Some(profile.as_os_str())
    );
    let models = fs::read_to_string(profile.join("models.yml")).unwrap();
    let base = models
        .lines()
        .find_map(|s| s.trim().strip_prefix("baseUrl: "))
        .unwrap();
    assert!(models.contains(&format!("id: '{model_id}'")));
    let config = fs::read_to_string(profile.join("config.yml")).unwrap();
    if option("--mode") == "json" {
        assert!(args.iter().any(|s| s == "--no-tools"));
        assert!(args.iter().any(|s| s == "--no-session"));
        let mut input = String::new();
        io::stdin().read_to_string(&mut input).unwrap();
        assert!(input.contains("ChatQuestion"));
        complete(
            base,
            model_id,
            r#"{"role":"user","content":"ChatQuestion"}"#,
        );
        println!(r#"{{"type":"text_delta","delta":"Sample answer"}}"#);
        println!(r#"{{"type":"agent_end"}}"#);
        return;
    }
    assert_eq!(option("--mode"), "rpc-ui");
    assert_eq!(option("--approval-mode"), "always-ask");
    let sessions = Path::new(option("--session-dir"));
    assert!(sessions.starts_with(root));
    assert_eq!(home.parent(), sessions.parent());
    let roles = config
        .lines()
        .filter_map(|s| {
            s.trim()
                .strip_suffix(&format!(": eva-connection/{model_id}"))
        })
        // A newer OMP can know a role that Eva does not.
        .chain(work_tools::is_19_8_7().then_some("scout"))
        .map(|r| format!(r#"{{"role":"{r}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    let sid = option("--session-id");
    assert!(sid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'));
    let history = sessions.join(format!("{sid}.fixture.jsonl"));
    let mut messages = if history.exists() {
        fs::read_to_string(&history)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    let model = format!(
        r#"{{"provider":"eva-connection","id":"{model_id}","api":"openai-completions","baseUrl":"{base}"}}"#
    );

    println!(r#"{{"type":"ready","supportedProtocolVersions":[1,2]}}"#);
    let mut tools = work_tools::Peer::default();
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let id = field(&line, "id");
        let command = if line.contains(r#""type":"set_host_tools""#) {
            "set_host_tools"
        } else if line.contains(r#""type":"host_tool_result""#) {
            "host_tool_result"
        } else {
            field(&line, "type")
        };
        let reply = |data: &str| {
            println!(
                r#"{{"type":"response","command":"{command}","id":"{id}","success":true,"data":{data}}}"#
            )
        };
        if tools.consume(command, &line, &config, reply) {
            continue;
        }
        match command {
            "negotiate_protocol" => reply(r#"{"protocolVersion":2}"#),
            "get_subagents" => reply(r#"{"subagents":[]}"#),
            "get_session_stats" => reply(STATS),
            "abort" => reply("{}"),
            "get_available_models" => reply(&format!(r#"{{"models":[{model}]}}"#)),
            "get_model_picker" => reply(&format!(
                r#"{{"total":1,"rows":[{{"current":true,"provider":"eva-connection","id":"{model_id}","roles":[{roles}]}}]}}"#
            )),
            "get_state" => {
                let active = if Path::new("different-model").exists() {
                    model.replace(model_id, "different")
                } else {
                    model.clone()
                };
                let count = messages.len();
                reply(&format!(
                    r#"{{"sessionId":"{sid}","messageCount":{count},"model":{active}}}"#
                ));
            }
            "prompt" => {
                let text = field(&line, "message");
                assert!(text.bytes().all(|b| b.is_ascii_alphabetic()));
                if text == "Broken" {
                    reply("{}");
                    println!(r#"{{"type":"agent_start"}}"#);
                    println!(r#"{{"type":"message_end","message":{{"role":"assistant","stopReason":"error","errorMessage":"private provider details"}}}}"#);
                    println!(r#"{{"type":"turn_end"}}"#);
                    println!(r#"{{"type":"agent_end","isTerminal":true,"yielded":true}}"#);
                    println!(r#"{{"type":"prompt_result","status":"error","error":"private provider details"}}"#);
                    println!(r#"{{"type":"session_settled"}}"#);
                    continue;
                }
                messages.push(format!(r#"{{"role":"user","content":"{text}"}}"#));
                complete(base, model_id, &messages.join(","));
                messages.push(r#"{"role":"assistant","content":"Sample answer"}"#.into());
                fs::write(&history, messages.join("\n")).unwrap();
                reply("{}");
                println!(r#"{{"type":"agent_start"}}"#);
                println!(
                    r#"{{"type":"message_update","messageId":"{id}","assistantMessageEvent":{{"type":"text_delta","delta":"Sample answer"}}}}"#
                );
                println!(r#"{{"type":"agent_end","isTerminal":true}}"#);
            }
            "set_event_filter" | "set_ask_dialog" | "set_subagent_subscription" => reply("{}"),
            _ => panic!("unexpected RPC command"),
        }
    }
}
