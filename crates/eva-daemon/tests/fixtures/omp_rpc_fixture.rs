//! Standalone, std-only RPC peer for model_connections::tests::portable.
//! No tools, vendor libraries or shell. Only the test's two plain prompts.
#![forbid(unsafe_code)]
use std::env;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

// Eva writes compact JSON. This fixture uses only unescaped ASCII fields.
fn field<'a>(line: &'a str, name: &str) -> &'a str {
    let (_, value) = line.split_once(&format!(r#""{name}":""#)).unwrap();
    value.split_once('"').unwrap().0
}

fn complete(base: &str, messages: &str) {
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
    let body = format!(r#"{{"model":"openrouter/free","stream":true,"messages":[{messages}]}}"#);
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
    let option = |name| args.windows(2).find(|a| a[0] == name).unwrap()[1].as_str();
    assert_eq!(option("--mode"), "rpc-ui");
    assert_eq!(option("--approval-mode"), "always-ask");
    assert_eq!(option("--model"), "eva-connection/openrouter/free");
    assert!(args.iter().any(|a| a == "--offline"));

    let root = env::current_exe().unwrap().canonicalize().unwrap();
    let root = root.parent().unwrap();
    let home = PathBuf::from(env::var_os("HOME").unwrap());
    let sessions = Path::new(option("--session-dir"));
    assert!(home.starts_with(root) && sessions.starts_with(root));
    assert_eq!(home.parent(), sessions.parent());
    assert_eq!(
        env::var_os("USERPROFILE").as_deref(),
        Some(home.as_os_str())
    );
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
    let config = fs::read_to_string(profile.join("config.yml")).unwrap();
    let roles = config
        .lines()
        .filter_map(|s| s.trim().strip_suffix(": eva-connection/openrouter/free"))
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
        r#"{{"provider":"eva-connection","id":"openrouter/free","api":"openai-completions","baseUrl":"{base}"}}"#
    );

    println!(r#"{{"type":"ready","supportedProtocolVersions":[1,2]}}"#);
    for line in io::stdin().lock().lines() {
        let line = line.unwrap();
        let id = field(&line, "id");
        let command = field(&line, "type");
        let reply = |data: &str| {
            println!(
                r#"{{"type":"response","command":"{command}","id":"{id}","success":true,"data":{data}}}"#
            )
        };
        match command {
            "negotiate_protocol" => reply(r#"{"protocolVersion":2}"#),
            "get_subagents" => reply(r#"{"subagents":[]}"#),
            "abort" => reply("{}"),
            "get_available_models" => reply(&format!(r#"{{"models":[{model}]}}"#)),
            "get_model_picker" => reply(&format!(
                r#"{{"total":1,"rows":[{{"current":true,"provider":"eva-connection","id":"openrouter/free","roles":[{roles}]}}]}}"#
            )),
            "get_state" => {
                let active = if Path::new("different-model").exists() {
                    model.replace("openrouter/free", "different")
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
                messages.push(format!(r#"{{"role":"user","content":"{text}"}}"#));
                complete(base, &messages.join(","));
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
