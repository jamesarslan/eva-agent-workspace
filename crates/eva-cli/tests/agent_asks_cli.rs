//! `eva` asks the running Eva whether one of her agents started it. The mark in the environment can
//! be taken off, what Eva sees cannot.
#![cfg(any(unix, windows))]

mod common;

#[cfg(feature = "full")]
use std::io::Write;
#[cfg(feature = "full")]
#[cfg(windows)]
use std::net::TcpListener as Listener;
#[cfg(feature = "full")]
#[cfg(unix)]
use std::os::unix::net::UnixListener as Listener;
use std::path::Path;
use std::process::{Command, Output};

#[cfg(feature = "full")]
#[cfg(unix)]
/// Her local socket.
fn opens(home: &Path) -> Listener {
    let run = home.join("eva-home/run");
    std::fs::create_dir_all(&run).unwrap();
    let _ = std::fs::remove_file(run.join("eva.sock"));
    Listener::bind(run.join("eva.sock")).unwrap()
}

#[cfg(feature = "full")]
#[cfg(windows)]
const DEMO_TOKEN: &str = "demo-token-for-who-asks-0001";

#[cfg(feature = "full")]
#[cfg(windows)]
/// Windows has no such socket: her address, her token and the file that is there while she runs.
fn opens(home: &Path) -> Listener {
    let listener = Listener::bind("127.0.0.1:0").unwrap();
    let data = home.join("eva-home");
    std::fs::create_dir_all(data.join("run")).unwrap();
    std::fs::write(data.join("run/project.pipe"), "demo").unwrap();
    std::fs::write(data.join("eva.toml"), format!("[server]\nbind = \"{}\"\n", listener.local_addr().unwrap())).unwrap();
    std::fs::write(data.join("secrets.env"), format!("EVA_API_BEARER_TOKEN={DEMO_TOKEN}\n")).unwrap();
    listener
}

#[cfg(feature = "full")]
/// An Eva that says this about every program that asks.
fn eva_says(home: &Path, agent: &'static str) {
    let listener = opens(home);
    let health = format!(r#"{{"status":"ok","data_dir":{}}}"#, serde_json::json!(home.join("eva-home")));
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut asked = Vec::new();
            let mut one = [0u8; 1];
            while !asked.ends_with(b"\r\n\r\n") && std::io::Read::read(&mut stream, &mut one).is_ok_and(|n| n > 0) {
                asked.push(one[0]);
            }
            let (status, body) = match asked.split(|byte| *byte == b' ').nth(1) {
                Some(b"/api/local/caller") => ("200 OK", format!(r#"{{"agent":{agent}}}"#)),
                Some(b"/api/health") => ("200 OK", health.clone()),
                _ => ("404 Not Found", "{}".to_string()),
            };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
}

fn eva(home: &Path, marked: bool, line: &[&str]) -> Output {
    let mut eva = Command::new(env!("CARGO_BIN_EXE_eva"));
    eva.args(line)
        .env("HOME", home.join("home"))
        .env("USERPROFILE", home.join("home"))
        .env("EVA_HOME", home.join("eva-home"))
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env_remove("EVA_STARTED_BY_EVA");
    if marked {
        // As in a terminal of the page that a phone opened.
        eva.env("EVA_STARTED_BY_EVA", "page");
    }
    common::run_eva_cmd(&mut eva)
}

fn scratch() -> tempfile::TempDir {
    let scratch = tempfile::tempdir().unwrap();
    for folder in ["home", "eva-home"] {
        std::fs::create_dir_all(scratch.path().join(folder)).unwrap();
    }
    std::fs::write(scratch.path().join("eva-home/eva.toml"), "[server]\nbind = \"127.0.0.1:1\"\n").unwrap();
    scratch
}

#[cfg(feature = "full")]
const RAISE: [&str; 2] = ["level", "balanced"];
const SET: [&str; 4] = ["settings", "set", "local.thinking_level", "low"];

fn settings(home: &Path) -> String {
    String::from_utf8(eva(home, false, &["settings"]).stdout).unwrap()
}

fn is_refused(out: &Output) -> bool {
    let said = String::from_utf8_lossy(&out.stderr);
    !out.status.success() && (said.contains("one of her agents started it") || said.contains("Only a person at this computer can raise it"))
}

#[cfg(feature = "full")]
#[test]
fn an_agent_without_the_mark_changes_nothing_and_a_person_does() {
    let scratch = scratch();
    let home = scratch.path();
    let before = settings(home);
    eva_says(home, "true");
    for line in [&RAISE[..], &SET, &["plugins", "off", "github:demo", "search"], &["project", "remove", "demo"], &["lanes", "use", "demo"], &["phone"]] {
        let out = eva(home, false, line);
        assert!(!out.status.success(), "{line:?}");
        assert!(is_refused(&out) || line == ["phone"], "{line:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    assert_eq!(settings(home), before);
    assert!(!home.join("eva-home/work-level.json").exists());
    // Looking and lowering stay free.
    for line in [&["level"][..], &["settings"], &["level", "safe"], &["version"]] {
        assert!(eva(home, false, line).status.success(), "{line:?}");
    }

    eva_says(home, "false");
    for line in [&RAISE[..], &SET] {
        let out = eva(home, false, line);
        assert!(out.status.success(), "{line:?}: {}", String::from_utf8_lossy(&out.stderr));
    }
    assert_ne!(settings(home), before);
}

#[cfg(feature = "full")]
/// An Eva that takes the request and never answers holds nobody up in silence, and lowering the
/// level needs no answer.
#[test]
fn when_eva_does_not_answer_the_command_says_that_it_waits() {
    let scratch = scratch();
    let home = scratch.path();
    let hangs = opens(home);
    let began = std::time::Instant::now();
    let out = eva(home, false, &["level", "safe"]);
    assert!(out.status.success() && began.elapsed().as_secs() < 10, "{:?}", began.elapsed());
    let waits = |line: &[&str]| String::from_utf8(eva(home, false, line).stderr).unwrap().contains("Eva runs but does not answer yet");
    std::thread::scope(|both| {
        let quiet = both.spawn(|| waits(&["--json", "settings", "set", "local.thinking_level", "low"]));
        assert!(waits(&SET));
        assert!(!quiet.join().unwrap(), "one JSON document and nothing else");
    });
    drop(hangs);
}

#[test]
fn without_a_running_eva_the_mark_decides() {
    let scratch = scratch();
    let home = scratch.path();
    let before = settings(home);
    assert!(is_refused(&eva(home, true, &SET)));
    assert_eq!(settings(home), before);
    assert!(eva(home, false, &SET).status.success());
}

#[cfg(feature = "full")]
/// A terminal in Eva's page that a phone opened carries the mark, and a person types there. She
/// changes settings, but the safety level goes up only at the computer.
#[test]
fn with_the_mark_what_eva_sees_decides_except_for_the_level() {
    let scratch = scratch();
    let home = scratch.path();
    let before = settings(home);
    eva_says(home, "false");
    assert!(is_refused(&eva(home, true, &RAISE)));
    let out = eva(home, true, &SET);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_ne!(settings(home), before);
}

#[cfg(feature = "full")]
#[cfg(unix)]
/// Eva refuses for a reason, and the program that asked hears that reason. It says nothing about a
/// sign-in that is in order.
#[test]
fn a_connected_program_hears_why_eva_refuses() {
    const WHY: &str = "Eva does not do this for a program that one of her agents started.";
    let scratch = scratch();
    let run = scratch.path().join("eva-home/run");
    std::fs::create_dir_all(&run).unwrap();
    let listener = Listener::bind(run.join("eva.sock")).unwrap();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut asked = vec![0u8; 4096];
            let read = std::io::Read::read(&mut stream, &mut asked).unwrap_or(0);
            let (status, body) = if asked[..read].starts_with(b"GET ") {
                ("401 Unauthorized", r#"{"error":"Invalid bearer token"}"#.to_string())
            } else {
                ("403 Forbidden", format!(r#"{{"error":"{WHY}","code":"started_by_an_agent"}}"#))
            };
            let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    let mut asks = Command::new(env!("CARGO_BIN_EXE_eva"))
        .args(["mcp", "serve"])
        .env("HOME", scratch.path().join("home"))
        .env("USERPROFILE", scratch.path().join("home"))
        .env("EVA_HOME", scratch.path().join("eva-home"))
        .env("EVA_NO_FIXED_PATHS", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let lines = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"demo","version":"1"}}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"eva_spaces_save","arguments":{"space":"notes","title":"Doors","body_md":"Blue."}}}"#, "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"eva_runs_list","arguments":{}}}"#, "\n",
    );
    asks.stdin.take().unwrap().write_all(lines.as_bytes()).unwrap();
    let out = asks.wait_with_output().unwrap();
    let said: Vec<&str> = std::str::from_utf8(&out.stdout).unwrap().lines().collect();
    assert!(said[1].contains(WHY) && !said[1].contains("token"), "{}", said[1]);
    assert!(said[2].contains("sign-in token"), "{}", said[2]);
}
