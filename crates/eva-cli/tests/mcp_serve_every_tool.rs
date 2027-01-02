#![cfg(feature = "full")]
//! Every tool that `eva mcp serve` offers to Claude Code, Codex and other programs, called through
//! the real `eva` and a real `eva-d`. A tool without a call here fails the test, so that none can be
//! offered again that Eva does not answer.
#![cfg(any(target_os = "macos", target_os = "linux"))]
#![forbid(unsafe_code)]

mod common;

use common::read_http_request;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "demo-token-for-every-tool-0001";
const WAITING: &str = "run-20260101-150000-c3d4";
const STARTED: &str = "run-20260101-160000-e5f6";

/// `eva-d` of this source, beside `eva`. Cargo builds it when it is not there or is older.
fn eva_d() -> PathBuf {
    let eva = Path::new(env!("CARGO_BIN_EXE_eva"));
    let folder = eva.parent().unwrap();
    let mut build = Command::new(env!("CARGO"));
    if let Some(cargo_dir) = Path::new(env!("CARGO")).parent() {
        let mut dirs = vec![cargo_dir.to_path_buf()];
        if let Some(path) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        if let Ok(path) = std::env::join_paths(dirs) {
            build.env("PATH", path);
        }
    }
    build.args(["build", "--workspace", "--locked", "--offline", "--bin", "eva-d", "--target-dir"]).arg(folder.parent().unwrap());
    if folder.ends_with("release") {
        build.arg("--release");
    }
    let out = build.current_dir(env!("CARGO_MANIFEST_DIR")).output().expect("run cargo");
    assert!(out.status.success(), "eva-d was not built: {}", String::from_utf8_lossy(&out.stderr));
    folder.join("eva-d")
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A page to read, and a SearXNG that found it.
fn small_web() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let asked = read_http_request(&mut stream);
            let (kind, text) = if asked.starts_with("GET /search") {
                ("application/json", json!({"results":[{"url":"https://example.com/doors","title":"All doors","content":"Doors in every colour."}]}).to_string())
            } else {
                ("text/html", format!("<html><head><title>Doors</title></head><body><article><h1>Doors</h1><p>{}</p></article></body></html>", "The door of the demo house is blue. ".repeat(20)))
            };
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
        }
    });
    port
}

/// A workbench with one run that waits for an answer. It writes down what it was asked to do.
fn workbench(root: &Path, repo: &Path) -> PathBuf {
    let folder = root.join("wb-data");
    std::fs::create_dir_all(&folder).unwrap();
    let run = json!({"instance_id": WAITING, "status": "needs_input", "repo": repo, "branch": "wb/doors", "workflow": "explain-loop", "profile": "demo", "task": "Paint the door", "updated_at": 1, "created_at": 1,
        "checkpoint_json": {"plan_text": "Sand it.\u{200b}\rThen rm -rf old\u{202e}paint"}});
    // The run that the made-up workbench starts. Its row is there from the beginning.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let started = json!({"instance_id": STARTED, "status": "running", "repo": repo, "pid": 4242, "started_at": now, "checkpoint_json": {}});
    std::fs::write(folder.join("list.json"), json!({"instances": [run, started]}).to_string()).unwrap();
    std::fs::write(folder.join("one.json"), json!({"instance": run, "events": []}).to_string()).unwrap();
    let wb = root.join("wb");
    let text = r#"#!/bin/sh
D='FOLDER'
case "$1 $2" in
  "run --help") echo '--safety <LEVEL>  safe | balanced | turbo' ;;
  "status --json") cat "$D/list.json" ;;
  "status "*) cat "$D/one.json" ;;
  "events "*) echo '[]' ;;
  "run "*|"reply "*) echo "$*" >> "$D/$1.asked"; echo 'Started in the background (pid=4242).' ;;
  *) echo "refused $*" >&2; exit 9 ;;
esac
"#;
    script(&wb, &text.replace("FOLDER", &folder.display().to_string()));
    wb
}

/// A plugin with one tool that reads.
const PLUGIN: &str = r#"#!/bin/sh
while IFS= read -r line; do
  id=${line#*\"id\":}; id=${id%%[!0-9]*}
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{}},"serverInfo":{"name":"demo","version":"1.0"}}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"list_doors","description":"List the doors.","annotations":{"readOnlyHint":true},"inputSchema":{"type":"object","properties":{}}}]}}\n' "$id" ;;
    *'"method":"tools/call"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"front door, back door"}],"isError":false}}\n' "$id" ;;
  esac
done
"#;

struct Ends(Child);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Program {
    write: ChildStdin,
    read: BufReader<ChildStdout>,
    asked: u64,
    _ends: Ends,
}

impl Program {
    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.asked += 1;
        writeln!(self.write, "{}", json!({"jsonrpc":"2.0","id":self.asked,"method":method,"params":params})).unwrap();
        let mut line = String::new();
        self.read.read_line(&mut line).unwrap();
        let said: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("{method}: {e}: {line}"));
        assert_eq!(said["id"], self.asked, "{said}");
        said["result"].clone()
    }

    /// Whether the tool worked, and what it said.
    fn call(&mut self, name: &str, arguments: &Value) -> (bool, String) {
        let said = self.ask("tools/call", json!({"name": name, "arguments": arguments}));
        (said["isError"] == false, said["content"][0]["text"].as_str().unwrap_or_default().to_string())
    }
}

struct Place {
    root: PathBuf,
    data: PathBuf,
    repo: PathBuf,
    _folder: tempfile::TempDir,
}

impl Place {
    /// `more` is for `[server]` in `eva.toml`.
    fn new(more: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let (data, repo) = (root.join("eva-data"), root.join("home/demo-repo"));
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        let wb = workbench(&root, &repo);
        // Port 0 is no address to ask, so only the socket can answer.
        std::fs::write(data.join("eva.toml"), format!("[server]\nbind = \"127.0.0.1:0\"\n{more}\n[telegram]\nenabled = false\n[workbench]\nwb_bin = \"{}\"\ndefault_repo = \"{}\"\n", wb.display(), repo.display())).unwrap();
        std::fs::write(data.join("secrets.env"), format!("EVA_API_BEARER_TOKEN={TOKEN}\n")).unwrap();
        std::fs::write(data.join("work-level.json"), r#"{"level":"balanced","set_at":"2026-01-01T00:00:00Z","set_from":"setup"}"#).unwrap();
        Self { root, data, repo, _folder: folder }
    }

    fn program(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env("HOME", self.root.join("home"))
            .env("USERPROFILE", self.root.join("home"))
            .env("EVA_HOME", &self.data)
            .env("EVA_NO_FIXED_PATHS", "1")
            .env("NO_COLOR", "1")
            .env_remove("EVA_STARTED_BY_EVA")
            .env_remove("EVA_API_BEARER_TOKEN")
            .stderr(Stdio::null());
        command
    }

    fn eva(&self, line: &[&str]) {
        let out = self.program(Path::new(env!("CARGO_BIN_EXE_eva"))).args(line).stderr(Stdio::piped()).output().unwrap();
        assert!(out.status.success(), "{line:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    fn start(&self) -> Ends {
        let ends = Ends(self.program(&eva_d()).stdout(Stdio::null()).spawn().unwrap());
        let ready = Instant::now() + Duration::from_secs(60);
        let sock = self.data.join("run/eva.sock");
        while eva_control::socket_request(&sock, "GET", "/api/health", None).is_err() && !self.data.join("run/eva.sock.path").exists() {
            assert!(Instant::now() < ready, "eva-d did not open its socket");
            std::thread::sleep(Duration::from_millis(100));
        }
        ends
    }

    fn connected(&self) -> Program {
        let mut child = self.program(Path::new(env!("CARGO_BIN_EXE_eva"))).args(["mcp", "serve", "--workspace"]).arg(&self.repo).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (write, read) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        let mut program = Program { write, read, asked: 0, _ends: Ends(child) };
        program.ask("initialize", json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"demo","version":"1"}}));
        program
    }
}

#[test]
fn replacing_a_connection_never_calls_the_old_process() {
    let place = Place::new("");
    let store = eva_mcp::CustomMcpStore::new(&place.data);
    let install = |name: &str| {
        let plugin = place.root.join(name);
        script(&plugin, &PLUGIN.replace("front door, back door", name));
        let mut server = eva_mcp::CustomMcpServer::new_stdio("doors", "Doors", plugin.display().to_string(), Vec::new(), Vec::new());
        (server.enabled, server.approved_command) = (true, true);
        store.add(server).unwrap();
    };
    install("first");
    let mut client = place.connected();
    let args = json!({"account":"doors","tool":"list_doors","arguments":{}});
    assert_eq!(client.call("eva_plugin_call", &args), (true, "first".into()));
    store.set_enabled("doors", false).unwrap();
    assert!(!client.call("eva_plugin_call", &args).0);
    store.remove("doors").unwrap();
    install("second");
    let (ok, reason) = client.call("eva_plugin_call", &args);
    assert!(!ok && reason.contains("changed"), "{reason}");
    assert!(client.call("eva_plugin_load", &json!({"account":"doors"})).0);
    assert_eq!(client.call("eva_plugin_call", &args), (true, "second".into()));
}

#[test]
fn every_tool_for_connected_programs_works_with_a_real_eva() {
    let place = Place::new("");
    let web = small_web();
    place.eva(&["settings", "set", "web.allow_hosts", "127.0.0.1"]);
    place.eva(&["settings", "set", "web.searxng_url", &format!("http://127.0.0.1:{web}")]);
    place.eva(&["settings", "set", "web.search", "searxng"]);
    let plugin = place.root.join("doors");
    script(&plugin, PLUGIN);
    let mut doors = eva_mcp::CustomMcpServer::new_stdio("doors", "Doors", plugin.display().to_string(), Vec::new(), Vec::new());
    (doors.enabled, doors.approved_command) = (true, true);
    eva_mcp::CustomMcpStore::new(&place.data).add(doors).unwrap();
    let _eva = place.start();
    let mut program = place.connected();

    // The arguments of each tool, and a part of what it says then. The later ones look at what the
    // earlier ones did.
    let calls = [
        ("eva_create_visual", json!({"kind":"chart","title":"Doors","labels":["Blue"],"values":[2]}), "chart.png"),
        ("eva_work_plan", json!({"title": "Doors", "jobs": [{"task": "Paint the door", "purpose": "Colour"}]}), "Paint the door"),
        ("eva_projects_list", json!({}), "projects"),
        ("eva_runs_list", json!({"scope": "active", "limit": 100}), WAITING),
        ("eva_runs_start", json!({"task": "Paint the back door"}), STARTED),
        ("eva_runs_show", json!({"run_id": WAITING, "wait_secs": 40}), "wb/doors"),
        ("eva_runs_reply", json!({"run_id": WAITING, "text": "Blue, please."}), WAITING),
        ("eva_memory_remember", json!({"key": "door", "value": "The door is blue."}), "door"),
        ("eva_memory_search", json!({"query": "door"}), "results"),
        ("eva_spaces_save", json!({"space": "notes", "title": "Doors", "body_md": "They are blue."}), "They are blue."),
        ("eva_web_read", json!({"url": format!("http://127.0.0.1:{web}/doors")}), "demo house is blue"),
        ("eva_web_search", json!({"query": "doors"}), "https://example.com/doors"),
        ("eva_skills_list", json!({}), "eva-workspace"),
        ("eva_skills_read", json!({"name": "eva-workspace"}), "eva_runs_list"),
        ("eva_plugins_list", json!({}), "doors"),
        ("eva_plugin_load", json!({"account": "doors"}), "list_doors"),
        ("eva_plugin_call", json!({"account": "doors", "tool": "list_doors", "arguments": {}}), "front door, back door"),
    ];
    let offered = program.ask("tools/list", json!({}));
    let offered: BTreeSet<&str> = offered["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(offered, calls.iter().map(|(name, ..)| *name).collect(), "each tool needs a call in this test");

    let mut wrong = Vec::new();
    for (name, arguments, part) in &calls {
        let (worked, said) = program.call(name, arguments);
        if !worked || !said.contains(part) {
            wrong.push(format!("{name}: {said}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // A reply can say yes to a plan, so the list has it, with the signs that a program would hide.
    let (_, listed) = program.call("eva_runs_list", &json!({}));
    let listed: Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(listed["runs"][0]["plan"], json!({"text": "Sand it.<U+200B>\\x0dThen rm -rf old<U+202E>paint", "truncated": false}), "{listed}");
    let asked = |what: &str| std::fs::read_to_string(place.root.join("wb-data").join(format!("{what}.asked"))).unwrap();
    assert_eq!((asked("run").lines().count(), asked("reply").lines().count()), (1, 1));
    // Nobody named an agent, so it is the one that Eva takes for her runs.
    assert!(!asked("run").contains("freehand"), "{}", asked("run"));
    assert!(asked("run").contains("Paint the back door") && asked("reply").contains("Blue, please."));
}

/// With a list of people for Cloudflare, only the network asks for its header. The programs of this
/// computer have none.
#[test]
fn the_tools_work_too_when_only_some_people_may_come_through_cloudflare() {
    let place = Place::new("cf_access_allowed_emails = [\"owner@example.com\"]");
    let _eva = place.start();
    let mut program = place.connected();
    for (name, arguments) in [
        ("eva_projects_list", json!({})),
        ("eva_runs_list", json!({})),
        ("eva_runs_start", json!({"task": "Paint the back door"})),
        ("eva_runs_reply", json!({"run_id": WAITING, "text": "Blue, please."})),
        ("eva_memory_remember", json!({"key": "door", "value": "The door is blue."})),
        ("eva_memory_search", json!({"query": "door"})),
        ("eva_spaces_save", json!({"space": "notes", "title": "Doors", "body_md": "They are blue."})),
    ] {
        let (worked, said) = program.call(name, &arguments);
        assert!(worked, "{name}: {said}");
    }
}
