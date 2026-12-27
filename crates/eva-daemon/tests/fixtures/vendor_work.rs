//! Offline peer for Work tests. The status probes and turns are separate
//! processes. No provider, real profiles, tools, shell or network.
#![forbid(unsafe_code)]
use std::{
    env, fs,
    io::{self, BufRead, Read},
    path::Path,
};

const CODEX: &str = "01234567-89ab-4cde-8fed-0123456789ab";
const ACP: &str = "20250312-102500-abc012";
const ID: &str = "vp_0123456789abcdef0123456789abcdef";

fn field<'a>(s: &'a str, name: &str) -> &'a str {
    s.split_once(&format!(r#""{name}":""#))
        .unwrap()
        .1
        .split('"')
        .next()
        .unwrap()
}

fn main() {
    let a: Vec<_> = env::args().skip(1).collect();
    let option = |key| a.windows(2).find(|p| p[0] == key).unwrap()[1].as_str();
    let first = a[0].as_str();
    let name = match first {
        "exec" | "app-server" => "CODEX_HOME",
        "-p" | "auth" => "CLAUDE_CONFIG_DIR",
        "acp" | "status" => "FREEHAND_HOME",
        "--mode" | "config" => "EVA_WORK_LEVEL",
        "--profile" => "OMP_PROFILE",
        _ => panic!(),
    };
    let home = env::var(name).unwrap();
    if name == "OMP_PROFILE" {
        assert_eq!(home, format!("eva-{}", &ID[3..]));
        assert_eq!(a[1], home);
    } else if name != "EVA_WORK_LEVEL" {
        assert!(Path::new(&home).ends_with(Path::new("agent-profiles").join(ID)));
    }
    let identity = if Path::new("changed").exists() {
        "other"
    } else {
        "sample"
    };
    if env::current_dir().unwrap().ends_with(ID) {
        if Path::new("pause").exists() {
            fs::write("checking", b"").unwrap();
            for _ in 0..500 {
                if !Path::new("pause").exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        match first {
            "app-server" => {
                assert_eq!(a, ["app-server", "--listen", "stdio://"]);
                for line in io::stdin().lock().lines() {
                    match field(&line.unwrap(), "method") {
                        "initialize" => println!(r#"{{"id":1,"result":{{"userAgent":"test"}}}}"#),
                        "initialized" => {},
                        "account/read" => {
                            println!(r#"{{"id":2,"result":{{"account":{{"type":"chatgpt","email":"{identity}","planType":"plus"}},"requiresOpenaiAuth":true}}}}"#);
                            break;
                        }
                        _ => panic!(),
                    }
                }
            }
            "auth" => {
                assert_eq!(a, ["auth", "status", "--json"]);
                println!(r#"{{"loggedIn":true,"authMethod":"claude.ai","email":"{identity}","configDirectory":{home:?}}}"#);
            }
            "status" => println!("Signed in with ChatGPT as {identity}\nUsing ChatGPT plan · Manage usage\nNo API keys (none)\nProvider of new sessions: openai-responses"),
            "--profile" => {
                assert_eq!(a[2..], ["usage", "accounts", "--json", "--no-extensions"]);
                println!(r#"{{"accounts":[{{"provider":"openai-codex","identityKey":"{identity}"}}]}}"#);
            }
            _ => panic!(),
        }
        return;
    }
    assert!(env::current_dir().unwrap().ends_with("Work sample"));
    assert_eq!(env::var("EVA_STARTED_BY_EVA").unwrap(), "1");
    assert_eq!(
        env::var("EVA_WORK_LEVEL").unwrap(),
        if first == "acp" { "turbo" } else { "safe" }
    );
    if a.ends_with(&["config", "list", "--json"].map(String::from)) {
        // The person's own OMP settings allow a tool that Eva must still hear about.
        println!(r#"{{"tools.approval":{{"value":{{"bash":"allow"}}}},"bash.patterns":{{"value":[]}}}}"#);
        return;
    }
    let prior = fs::read_to_string("seen").ok();
    let wrong = Path::new("other-session").exists();
    match first {
        "exec" | "-p" => {
            let mut line = String::new();
            io::stdin().read_to_string(&mut line).unwrap();
            assert!(!line.trim().is_empty());
            let sid = if first == "exec" {
                assert_eq!(a[1..4], ["--json", "--sandbox", "read-only"]);
                let rest = if a.get(4).map(String::as_str) == Some("--skip-git-repo-check") {
                    &a[5..]
                } else {
                    &a[4..]
                };
                if prior.is_some() {
                    assert_eq!(rest, ["resume", CODEX, "-"])
                } else {
                    assert_eq!(rest, ["-"])
                };
                CODEX
            } else {
                assert_eq!(option("--permission-mode"), "plan");
                let id = option(if prior.is_some() {
                    "--resume"
                } else {
                    "--session-id"
                });
                if let Some(p) = prior {
                    assert_eq!(p, id)
                }
                id
            };
            fs::write("seen", sid).unwrap();
            if line.trim() == "Hold" {
                fs::write("busy", b"").unwrap();
                for _ in 0..500 {
                    if Path::new("release").exists() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            }
            let sid = if wrong {
                "12345678-9abc-4def-8123-456789abcdef"
            } else {
                sid
            };
            if line.trim() == "Incomplete" {
                eprintln!("synthetic diagnostic excluded from output");
                if first == "exec" {
                    println!(r#"{{"type":"thread.started","thread_id":"{sid}"}}"#);
                } else {
                    println!(r#"{{"type":"system","subtype":"init","session_id":"{sid}"}}"#);
                }
                return;
            }
            if first == "exec" {
                println!(r#"{{"type":"thread.started","thread_id":"{sid}"}}"#);
                println!(
                    r#"{{"type":"item.completed","item":{{"type":"agent_message","text":"Reply"}}}}"#
                );
                println!(r#"{{"type":"turn.completed"}}"#);
            } else {
                println!(r#"{{"type":"system","subtype":"init","session_id":"{sid}"}}"#);
                println!(
                    r#"{{"type":"assistant","session_id":"{sid}","message":{{"content":[{{"type":"text","text":"Reply"}}]}}}}"#
                );
                println!(r#"{{"type":"result","session_id":"{sid}","is_error":false}}"#);
            }
        }
        "acp" => {
            for line in io::stdin().lock().lines() {
                let line = line.unwrap();
                let id = line
                    .split_once("\"id\":")
                    .unwrap()
                    .1
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap();
                let result = match field(&line, "method") {
                    "initialize" => {
                        r#"{"protocolVersion":1,"agentInfo":{"name":"freehand"}}"#.to_owned()
                    }
                    "session/new" => {
                        assert!(prior.is_none());
                        format!(r#"{{"sessionId":"{ACP}"}}"#)
                    }
                    "session/load" => {
                        assert_eq!(field(&line, "sessionId"), ACP);
                        assert_eq!(prior.as_deref(), Some(ACP));
                        if wrong {
                            r#"{"sessionId":"changed"}"#.to_owned()
                        } else {
                            "{}".to_owned()
                        }
                    }
                    "session/prompt" => {
                        assert_eq!(field(&line, "sessionId"), ACP);
                        fs::write("seen", ACP).unwrap();
                        println!(
                            r#"{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"{ACP}","update":{{"sessionUpdate":"agent_message_chunk","content":{{"type":"text","text":"Reply"}}}}}}}}"#
                        );
                        r#"{"stopReason":"end_turn"}"#.to_owned()
                    }
                    _ => panic!(),
                };
                println!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
            }
        }
        "--profile" | "--mode" => {
            if first == "--profile" {
                assert_eq!(a[2..5], ["--offline", "--provider", "openai-codex"]);
                assert!(a.iter().any(|s| s == "--no-extensions"));
            } else {
                assert_eq!(option("--preset"), "review");
            }
            let mut active = "basic";
            let mut effort = "high";
            if first == "--mode" && a.iter().any(|s| s == "--model") {
                match option("--model") {
                    "openai-codex/basic:high" => {}
                    // A model picked in the session, passed again when the session resumes.
                    "openrouter/demo/new:free" => active = "demo/new:free",
                    "openrouter/demo/new:free:low" => {
                        active = "demo/new:free";
                        effort = "low";
                    }
                    unexpected => panic!("unexpected primary {unexpected}"),
                }
            }
            assert_eq!(option("--mode"), "rpc-ui");
            assert_eq!(option("--approval-mode"), "always-ask");
            let settings = fs::read_to_string(option("--config")).unwrap();
            assert!(settings.contains(r#""bash":"prompt""#) && settings.contains(r#""read":"prompt""#));
            let sid = option("--session-id");
            if let Some(p) = &prior {
                assert_eq!(p, sid)
            }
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
                    "get_session_stats" => reply("{}"),
                    "get_available_models" if first == "--mode" => {
                        reply(r#"{"models":[{"provider":"openai-codex","id":"basic"},{"provider":"openrouter","id":"demo/new:free","baseUrl":"omit"},{"provider":"invalid/path","id":"omit"}]}"#)
                    }
                    "set_model" if first == "--mode" => {
                        assert_eq!(field(&line, "provider"), "openrouter");
                        assert_eq!(field(&line, "modelId"), "demo/new:free");
                        if !Path::new("refuse").exists() {
                            active = "demo/new:free";
                            if line.contains("\"thinkingLevel\":\"low\"") { effort = "low"; }
                            println!(r#"{{"type":"model_changed"}}"#);
                        }
                        reply("{}");
                    }
                    "get_state" => {
                        let provider = if Path::new("changed-provider").exists() {
                            "different"
                        } else if active != "basic" {
                            "openrouter"
                        } else {
                            "openai-codex"
                        };
                        let count = usize::from(Path::new("seen").exists());
                        let level = if Path::new("changed-effort").exists() { "medium" } else { effort };
                        reply(&format!(
                            r#"{{"sessionId":"{sid}","messageCount":{count},"thinkingLevel":"{level}","model":{{"provider":"{provider}","id":"{active}","headers":{{"private":"omit"}}}}}}"#
                        ));
                    }
                    "prompt" => {
                        fs::write("seen", sid).unwrap();
                        reply("{}");
                        println!(r#"{{"type":"agent_start"}}"#);
                        println!(
                            r#"{{"type":"message_update","messageId":"{id}","assistantMessageEvent":{{"type":"text_delta","delta":"Reply"}}}}"#
                        );
                        println!(r#"{{"type":"agent_end","isTerminal":true}}"#);
                    }
                    "set_event_filter"
                    | "set_ask_dialog"
                    | "set_subagent_subscription"
                    | "abort" => reply("{}"),
                    _ => panic!(),
                }
            }
        }
        _ => panic!(),
    }
    eprintln!("synthetic diagnostic excluded from output");
}
