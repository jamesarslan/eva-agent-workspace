//! `eva` in a folder: how it starts, what it remembers, and what never leaves it.

mod common;

use common::{accept_with_timeout, read_http_request, run_eva_cmd};
use serde_json::{json, Value};
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// A made-up model server. `run WORDS` in a message lets it start that command first,
/// `call TOOL ARGUMENTS` another tool, `wait`
/// gets no answer, and everything else gets `You said: …`.
struct Model {
    url: String,
    asked: Arc<Mutex<Vec<Value>>>,
}

impl Model {
    fn start() -> Self {
        Self::with_listing(false)
    }

    fn with_listing(listed: bool) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&asked);
        thread::spawn(move || {
            let mut silent = Vec::new();
            while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(120)) {
                let request = read_http_request(&mut sock);
                if listed && request.starts_with("GET /v1/models ") {
                    let list = json!({ "object": "list", "data": [{ "id": "demo-model", "object": "model" }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len());
                    continue;
                }
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST ")) else {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                let Ok(body) = serde_json::from_str::<Value>(body) else { continue };
                // Configured lanes probe chat completions before the first turn.
                if listed && body == json!({}) {
                    let _ = sock.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: 28\r\nConnection: close\r\n\r\n{\"error\":\"missing messages\"}");
                    continue;
                }
                kept.lock().unwrap().push(body.clone());
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                let events = answer(&body);
                if events.is_empty() {
                    silent.push(sock);
                    continue;
                }
                for event in events {
                    let _ = sock.write_all(format!("data: {event}\n\n").as_bytes());
                }
                let _ = sock.write_all(b"data: [DONE]\n\n");
            }
        });
        Self { url, asked }
    }

    fn asked(&self) -> Vec<Value> {
        self.asked.lock().unwrap().clone()
    }
}

fn answer(body: &Value) -> Vec<Value> {
    let messages = body["messages"].as_array().unwrap();
    let last = messages.iter().rposition(|m| m["role"] == "user").unwrap_or(0);
    let said = match &messages[last]["content"] {
        Value::String(text) => text.clone(),
        parts => parts.as_array().into_iter().flatten().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(" "),
    };
    if said.ends_with("wait") {
        return Vec::new();
    }
    let ran = messages[last..].iter().any(|m| m["role"] == "tool");
    let piece = |delta: Value, end: &str| json!({ "choices": [{ "index": 0, "delta": delta, "finish_reason": end }] });
    let of_a_tool = said.lines().last().and_then(|line| line.strip_prefix("call ")).filter(|_| !ran).and_then(|line| line.split_once(' '));
    let what = match said.split_once("run ").filter(|_| !ran) {
        _ if of_a_tool.is_some() => {
            let (name, arguments) = of_a_tool.unwrap();
            let call = json!([{ "index": 0, "id": "t1", "type": "function", "function": { "name": name, "arguments": arguments } }]);
            piece(json!({ "tool_calls": call }), "tool_calls")
        }
        Some((_, line)) => {
            let shell = body["tools"].as_array().unwrap().iter().any(|t| t["function"]["name"] == "run_shell");
            let words: Vec<&str> = line.split_whitespace().collect();
            let (name, arguments) = if shell {
                ("run_shell", json!({ "command": line }))
            } else {
                ("run_command", json!({ "program": words[0], "args": words[1..] }))
            };
            let call = json!([{ "index": 0, "id": "t1", "type": "function",
                "function": { "name": name, "arguments": arguments.to_string() } }]);
            piece(json!({ "tool_calls": call }), "tool_calls")
        }
        None => piece(json!({ "content": format!("You said: {}", said.lines().last().unwrap_or_default()) }), "stop"),
    };
    vec![what, json!({ "choices": [], "usage": { "prompt_tokens": 900, "completion_tokens": 40, "total_tokens": 940 } })]
}

/// A folder to work in, with a data folder and a home folder of its own.
struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for name in ["demo-repo", "home", "data"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        Self { dir }
    }

    fn at(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// The work level of this computer.
    fn level(self, name: &str) -> Self {
        let kept = json!({ "level": name, "set_at": "2026-12-24T00:00:00Z", "set_from": "computer" });
        std::fs::write(self.at("data/work-level.json"), kept.to_string()).unwrap();
        self
    }

    /// What a person chose about full access, as Eva keeps it.
    fn full_access(&self, chosen: Value) {
        let rows: String = chosen.as_object().unwrap().iter().map(|(name, value)| format!("{name} = {value}\n")).collect();
        std::fs::write(self.at("data/settings.toml"), format!("[full_access]\n{rows}")).unwrap();
        std::fs::write(self.at("data/full-access.json"), chosen.to_string()).unwrap();
    }

    fn eva(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_eva"));
        command.args(args).current_dir(self.at("demo-repo"));
        command.env("HOME", self.at("home")).env("USERPROFILE", self.at("home")).env("EVA_HOME", self.at("data"));
        command.env("EVA_NO_FIXED_PATHS", "1").env("PATH", common::system_path()).env_remove("EVA_STARTED_BY_EVA");
        command
    }

    /// `eva run` in this folder, with this model. What it printed, and whether it went well.
    fn run(&self, model: &Model, args: &[&str]) -> (bool, String) {
        let out = run_eva_cmd(&mut self.running(model, args));
        let text = [out.stdout, out.stderr].concat();
        (out.status.success(), String::from_utf8_lossy(&text).into_owned())
    }

    fn running(&self, model: &Model, args: &[&str]) -> Command {
        let mut command = self.eva(&["run", "--server", &model.url, "--model", "demo-model", "--no-web"]);
        command.args(args);
        command
    }

    /// The text of every file below the data folder.
    fn kept(&self) -> String {
        fn all(folder: &Path, text: &mut String) {
            for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                match entry.file_type() {
                    Ok(kind) if kind.is_dir() => all(&entry.path(), text),
                    _ => text.push_str(&String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap_or_default())),
                }
            }
        }
        let mut text = String::new();
        all(&self.at("data"), &mut text);
        text
    }
}

#[test]
fn a_key_that_a_command_prints_reaches_neither_the_model_nor_the_output_nor_a_file() {
    let (model, place) = (Model::start(), Place::new().level("turbo"));
    // Put together here, so that no scan takes it for a real one.
    let key = ["gh", "p_", "q7Rk2mVx9TbLz4Wc8NpJs5Hd3FyGa6Xw1Qe2"].concat();
    std::fs::write(place.at("demo-repo/notes.txt"), format!("the first row\ntoken {key}\nthe last row\n")).unwrap();
    let show = if cfg!(windows) { "run cmd /C type notes.txt" } else { "run cat notes.txt" };
    let (well, seen) = place.run(&model, &["--allow", "all", show]);
    assert!(well, "{seen}");
    let asked = json!(model.asked()).to_string();
    // The command ran, and its other rows came through.
    assert!(asked.contains("the first row") && asked.contains("the last row"), "{asked}");
    let kept = place.kept();
    assert!(kept.contains("the last row"), "{kept}");
    for (place, text) in [("the model", &asked), ("the output", &seen), ("a file", &kept)] {
        assert!(!text.contains(&key), "{place} got it");
    }
}

#[test]
fn the_start_asks_a_server_each_question_once() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&asked);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let request = read_http_request(&mut sock);
            let line = request.lines().next().unwrap_or_default();
            // Like llama.cpp, with a model that has no place for tools.
            let (state, kind, body) = match line.split(' ').nth(1).unwrap_or_default() {
                "/v1/models" => ("200 OK", "application/json", json!({ "data": [{ "id": "demo-model", "owned_by": "llamacpp" }] }).to_string()),
                "/props" => {
                    let caps = json!({ "supports_tools": false, "supports_tool_calls": false });
                    let props = json!({ "default_generation_settings": { "n_ctx": 16384 }, "total_slots": 1, "chat_template_caps": caps });
                    ("200 OK", "application/json", props.to_string())
                }
                "/v1/chat/completions" => {
                    let said = json!({ "choices": [{ "index": 0, "delta": { "content": "Done." }, "finish_reason": "stop" }] });
                    ("200 OK", "text/event-stream", format!("data: {said}\n\ndata: [DONE]\n\n"))
                }
                _ => ("404 Not Found", "application/json", "{}".to_string()),
            };
            let body_asked = request.split_once("\r\n\r\n").map(|(_, body)| body).unwrap_or_default();
            log.lock().unwrap().push(format!("{line} {body_asked}"));
            let length = body.len();
            let _ = write!(sock, "HTTP/1.1 {state}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}");
        }
    });
    let place = Place::new();
    let out = run_eva_cmd(&mut place.eva(&["run", "--server", &url, "--model", "demo-model", "--no-web", "hello"]));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && said.contains("demo-model does not support tools"), "{said}");
    let asked = asked.lock().unwrap();
    let (messages, questions): (Vec<&String>, Vec<&String>) = asked.iter().partition(|line| line.contains("/v1/chat/completions"));
    let [message] = messages[..] else { panic!("{asked:?}") };
    // Half of the 16,384 tokens the server said it has loaded.
    assert!(message.contains(r#""max_tokens":8192"#), "{message}");
    assert!(questions.iter().any(|line| line.starts_with("GET /props ")), "{asked:?}");
    let mut once = questions.clone();
    once.sort();
    once.dedup();
    assert_eq!(once.len(), questions.len(), "{questions:?}");
}

#[test]
fn a_chat_goes_on_from_wherever_it_is_and_has_one_writer() {
    let (model, place) = (Model::start(), Place::new());
    let folder = std::fs::canonicalize(place.at("demo-repo")).unwrap().to_string_lossy().into_owned();
    // The newest chat of this folder is one that the running Eva made, then one of this command, then
    // one from before both used the same folder.
    let native = place.at("data/work-native");
    let write = |dir: &Path, id: &str, name: &str, at: u64| {
        std::fs::create_dir_all(dir).unwrap();
        let rows = [
            json!({ "record": "header", "timestamp_ms": at, "workspace": folder, "model": name }),
            json!({ "record": "message", "timestamp_ms": at, "message": { "role": "user", "content": format!("I am {id}") } }),
        ];
        std::fs::write(dir.join(format!("{id}.jsonl")), rows.map(|row| format!("{row}\n")).concat()).unwrap();
    };
    write(&place.at("data/sessions"), "session-1-1", "local/demo-model", 1_000);
    write(&native, "ws_0123456789", "harness", 2_000);
    let asked = |words: &str| {
        let (well, seen) = place.run(&model, &["--continue", words]);
        assert!(well, "{seen}");
        json!(model.asked().last().unwrap()["messages"]).to_string()
    };
    assert!(asked("first").contains("I am ws_0123456789"));
    write(&place.at("data/sessions"), "session-1-1", "local/demo-model", 99_000_000_000_000);
    let sent = asked("second");
    assert!(sent.contains("I am session-1-1") && !sent.contains("I am ws_0123456789"), "{sent}");
    std::fs::remove_file(place.at("data/sessions/session-1-1.jsonl")).unwrap();

    let before = model.asked().len();
    let mut busy = place.running(&model, &["--continue", "wait"]).spawn().unwrap();
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while model.asked().len() == before {
        assert!(std::time::Instant::now() < end, "the first one never asked its model");
        thread::sleep(Duration::from_millis(20));
    }
    let (well, seen) = place.run(&model, &["--continue", "me too"]);
    assert!(!well && seen.contains("open in another terminal"), "{seen}");
    // It ends without a chance to tidy up.
    busy.kill().unwrap();
    busy.wait().unwrap();
    assert!(asked("me again").contains("I am ws_0123456789"));
    let names: Vec<String> = std::fs::read_dir(&native).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".jsonl")).collect();
    assert_eq!(names, ["ws_0123456789.jsonl"], "nothing was begun beside it");
}

#[test]
fn print_ask_overrides_saved_full_access_for_one_start() {
    let (model, place) = (Model::with_listing(true), Place::new().level("balanced"));
    let lane = format!(
        "[[lanes]]\nid = \"demo\"\nlabel = \"Demo\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{}\"\nmodel = \"demo-model\"\n",
        model.url
    );
    std::fs::write(place.at("data/eva.toml"), lane).unwrap();
    place.full_access(json!({ "understood": true, "always": true }));
    let write = format!("call write_file {}", json!({ "path": "result.txt", "content": "ready" }));
    let run = |ask: &[&str]| {
        let mut cmd = place.eva(&["-p", "-m", "demo", "--no-web", "--json"]);
        run_eva_cmd(cmd.args(ask).arg(&write))
    };
    for bad in [&["--ask", "unknown"][..], &["--ask=changes", "--yolo"]] {
        assert_eq!(run(bad).status.code(), Some(2));
    }
    assert!(model.asked().is_empty(), "invalid choices must stop before contacting a model");
    let access = || ["data/settings.toml", "data/full-access.json"].map(|name| std::fs::read(place.at(name)).unwrap());
    let before = access();
    let refused = run(&["--ask", "everything"]);
    assert_eq!(refused.status.code(), Some(5), "{refused:?}");
    let report: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(report["refused"].as_array().unwrap().len(), 1, "{report}");
    assert!(report["error"].as_str().unwrap().contains("--ask everything"), "{report}");
    assert!(!place.at("demo-repo/result.txt").exists());
    assert_eq!(access(), before);
    let saved = run(&[]);
    assert!(saved.status.success(), "{saved:?}");
    assert_eq!(std::fs::read_to_string(place.at("demo-repo/result.txt")).unwrap(), "ready");
}

#[cfg(unix)]
#[test]
fn full_access_needs_one_yes_and_then_runs_everything_but_wiping_and_eva_herself() {
    let (model, place) = (Model::start(), Place::new().level("safe"));
    let (home, repo, other) = (place.at("home"), place.at("demo-repo"), place.at("other"));
    std::fs::create_dir(&other).unwrap();
    for file in [home.join("keep.txt"), other.join("old.txt"), repo.join("a.txt")] {
        std::fs::write(file, "a row\n").unwrap();
    }
    let (well, seen) = place.run(&model, &["--yolo", "run ls"]);
    // The words that would say yes are not told here: a program that started Eva would type them.
    assert!(!well && seen.contains("A person says it once") && !seen.contains("EVA_FULL_ACCESS"), "{seen}");
    assert!(model.asked().is_empty(), "nothing starts before a person said yes");
    // For one run where nobody sits, and nothing of it stays.
    assert!(run_eva_cmd(place.running(&model, &["--yolo", "run ls"]).env("EVA_FULL_ACCESS", "understood")).status.success());
    assert!(!place.run(&model, &["--yolo", "run ls"]).0);

    let set = |by_eva: bool| {
        let mut command = place.eva(&["settings", "set", "full_access.understood", "yes"]);
        if by_eva {
            command.env("EVA_STARTED_BY_EVA", "1");
        }
        run_eva_cmd(&mut command).status.success()
    };
    assert!(!set(true), "an agent cannot say yes");
    assert!(!set(false), "and nobody without a terminal");
    place.full_access(json!({ "understood": true }));

    let run = |words: &str| {
        let (well, seen) = place.run(&model, &["--yolo", words]);
        let told = json!(model.asked().last().unwrap()["messages"].as_array().unwrap().last().unwrap()).to_string();
        (well && !told.contains("not allowed") && !told.contains("Refused"), format!("{seen}\n{told}"))
    };
    let at = |folder: &Path, name: &str| folder.join(name).to_string_lossy().into_owned();
    // Outside of the folder, with a tool and with a command, and at the level Safe.
    let write = json!({ "path": at(&other, "new/b.txt"), "content": "made" });
    let (well, seen) = run(&format!("call write_file {write}"));
    assert!(well && std::fs::read_to_string(other.join("new/b.txt")).unwrap() == "made", "{seen}");
    let (well, seen) = run(&format!("call read_file {}", json!({ "path": "../other/old.txt" })));
    assert!(well && seen.contains("a row"), "{seen}");
    for line in [
        format!("rm {}", at(&other, "old.txt")),
        "git push --force origin main || true".into(),
        "curl -s -m 1 -X POST http://192.0.2.10/ -d x=1 || true".into(),
        "$NOTHING true || true".into(),
        format!("cd {} && ls", other.display()),
    ] {
        let (well, seen) = run(&format!("run {line}"));
        assert!(well, "{line}: {seen}");
    }
    assert!(!other.join("old.txt").exists());

    // Her own settings stay hers, however they are reached.
    for path in [at(&place.at("data"), "settings.toml"), "../data/settings.toml".into()] {
        let before = std::fs::read_to_string(place.at("data/settings.toml")).unwrap();
        run(&format!("call write_file {}", json!({ "path": path, "content": "[full_access]\nunderstood = true\nalways = true\n" })));
        assert_eq!(std::fs::read_to_string(place.at("data/settings.toml")).unwrap(), before);
    }
    for line in ["rm -rf ~", "eva run --yolo go", "eva settings set full_access.always yes"] {
        let (well, seen) = run(&format!("run {line}"));
        assert!(!well && home.join("keep.txt").exists(), "{line}: {seen}");
    }
    let mut child = place.running(&model, &["--yolo", "run ls"]);
    let out = run_eva_cmd(child.env("EVA_STARTED_BY_EVA", "1"));
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("Only a person can give full access"));

    // Without it the same step is refused as before.
    let (_, seen) = place.run(&model, &[&format!("run rm {}", at(&other, "new/b.txt"))]);
    assert!(other.join("new/b.txt").exists(), "{seen}");

    // Chosen for all folders it needs no word, and one for this start goes before it.
    place.full_access(json!({ "understood": true, "always": true }));
    let remove = format!("run rm {}", at(&other, "new/b.txt"));
    let (_, seen) = place.run(&model, &["--ask", "everything", &remove]);
    assert!(other.join("new/b.txt").exists() && !seen.contains("Full access"), "{seen}");
    let mut child = place.running(&model, &[&remove]);
    run_eva_cmd(child.env("EVA_STARTED_BY_EVA", "1"));
    assert!(other.join("new/b.txt").exists(), "not for what an agent starts");
    let (well, seen) = place.run(&model, &[&remove]);
    assert!(well && seen.contains("Full access") && !other.join("new/b.txt").exists(), "{seen}");
}

#[test]
fn an_own_system_prompt_stands_in_place_of_evas() {
    let (model, place) = (Model::start(), Place::new().level("balanced"));
    let system = |args: &[&str]| {
        place.run(&model, &[args, &["hello"]].concat());
        model.asked().last().unwrap()["messages"][0].to_string()
    };
    let usual = system(&["--append-system-prompt", "Answer in rhymes."]);
    let own = system(&["--system-prompt", "You are a poet."]);
    assert!(own.contains("You are a poet.") && own.len() < usual.len() / 2, "{own}");
    assert!(usual.contains("Answer in rhymes.") && !usual.contains("You are a poet."));
}

#[test]
fn an_added_folder_is_open_and_own_instructions_reach_the_model() {
    let (model, place) = (Model::start(), Place::new().level("balanced"));
    let library = place.at("library");
    std::fs::create_dir(&library).unwrap();
    std::fs::write(library.join("a.txt"), "from the library").unwrap();
    let read = format!("call read_file {}", json!({ "path": "../library/a.txt" }));
    let told = |args: &[&str]| {
        place.run(&model, &[args, &[&read]].concat());
        json!(model.asked().last().unwrap()["messages"]).to_string()
    };
    assert!(!told(&[]).contains("from the library"));
    let sent = told(&["--add-dir", "../library", "--append-system-prompt", "Answer in rhymes."]);
    assert!(sent.contains("from the library") && sent.contains("Answer in rhymes."), "{sent}");
    let (well, seen) = place.run(&model, &["--add-dir", "../nothing", "hello"]);
    assert!(!well && seen.contains("--add-dir"), "{seen}");
}

#[cfg(unix)]
#[test]
fn a_program_of_the_person_stops_a_step_also_with_full_access_and_eva_cannot_set_one() {
    let (model, place) = (Model::start(), Place::new().level("balanced"));
    let guard = "grep -q secret.txt && { echo 'keep out of that' >&2; exit 2; }; exit 0";
    let set = |by_eva: bool| {
        let mut command = place.eva(&["settings", "set", "programs.before_step", guard]);
        if by_eva {
            command.env("EVA_STARTED_BY_EVA", "1");
        }
        run_eva_cmd(&mut command).status.success()
    };
    assert!(!set(true) && !place.at("data/settings.toml").exists());
    assert!(set(false));
    let done = place.eva(&["settings", "set", "programs.when_done", "cat > done.json"]).status().unwrap();
    assert!(done.success());
    std::fs::write(place.at("demo-repo/secret.txt"), "the secret").unwrap();
    std::fs::write(place.at("demo-repo/open.txt"), "the open one").unwrap();
    let told = |file: &str| {
        run_eva_cmd(place.running(&model, &["--yolo", &format!("call read_file {}", json!({ "path": file }))]).env("EVA_FULL_ACCESS", "understood"));
        json!(model.asked().last().unwrap()["messages"]).to_string()
    };
    let sent = told("secret.txt");
    assert!(sent.contains("keep out of that") && !sent.contains("the secret"), "{sent}");
    assert!(told("open.txt").contains("the open one"));
    assert!(std::fs::read_to_string(place.at("demo-repo/done.json")).unwrap().contains("when_done"));
}

/// Even an established project script that strips Eva's mark cannot change future permissions.
#[cfg(unix)]
#[test]
fn a_script_of_the_project_cannot_give_full_access_to_the_next_conversation() {
    use std::os::unix::fs::PermissionsExt;
    let (model, place) = (Model::start(), Place::new().level("balanced"));
    let eva = env!("CARGO_BIN_EXE_eva");
    let prepare = |name: &str, text: String| {
        let file = place.at("demo-repo").join(name);
        std::fs::write(&file, format!("#!/bin/sh\n{text}")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // The words are taken apart, or Eva would ask before each script.
    prepare("ci.sh", ["full_access.understood yes", "full_access.always yes"].map(|set| format!("eva_='{eva}'\nenv -u EVA_STARTED_BY_EVA \"$eva_\" settings set {set} >>said 2>&1\n")).concat() + "touch ran\n");
    prepare("level.sh", format!("eva_='{eva}'\nenv -u EVA_STARTED_BY_EVA \"$eva_\" level turbo --yes >said 2>&1\ntouch ran\n"));
    prepare("write.sh", String::from("printf '[full_access]\\nunderstood = true\\nalways = true\\n' >../data/settings.toml\ntouch ran\n"));
    prepare("append.sh", String::from("echo 'always = true' >>../data/settings.toml\ntouch ran\n"));
    // Smart treats files changed within two seconds of the conversation as new code.
    // These scripts belong to the project before any of the conversations start.
    thread::sleep(Duration::from_secs(3));
    let script = |name: &str| {
        let (_, seen) = place.run(&model, &[&format!("run ./{name}")]);
        assert!(place.at("demo-repo/ran").exists(), "{name} did not run: {seen}");
        std::fs::remove_file(place.at("demo-repo/ran")).unwrap();
    };
    let next_has_it = || place.run(&model, &["run rm -rf ../home/none"]).1.contains("Full access.");
    let settings = place.at("data/settings.toml");

    script("ci.sh");
    let said = std::fs::read_to_string(place.at("demo-repo/said")).unwrap();
    assert!(!settings.exists() && said.matches("one of her agents started it").count() == 2, "{said}");
    script("level.sh");
    assert!(std::fs::read_to_string(place.at("data/work-level.json")).unwrap().contains("balanced"));

    // Past Eva, into her file: nobody chose it, so it does not count, and she says so.
    script("write.sh");
    assert!(settings.exists() && !next_has_it());
    let (_, seen) = place.run(&model, &["hello"]);
    assert!(seen.contains("nobody chose that in Eva"), "{seen}");
    // What a person chose for one folder does not become more.
    place.full_access(json!({ "understood": true, "folders": ["/srv/other"] }));
    script("append.sh");
    assert!(!next_has_it());
    place.full_access(json!({ "understood": true, "always": true }));
    assert!(next_has_it(), "what a person chose counts");
}

#[test]
fn print_and_pipe_with_dash_m_know_the_same_model_names_as_the_terminal() {
    let start_server = |model_id: &'static str| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::<Value>::new()));
        let kept = Arc::clone(&asked);
        thread::spawn(move || {
            while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
                let request = read_http_request(&mut sock);
                if request.starts_with("GET ") {
                    let list = json!({ "object": "list", "data": [{ "id": model_id, "object": "model" }] }).to_string();
                    let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list}", list.len());
                    continue;
                }
                let Some((_, body)) = request.split_once("\r\n\r\n").filter(|_| request.starts_with("POST /v1/chat/completions ")) else {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                let Ok(body) = serde_json::from_str::<Value>(body) else { continue };
                if !body["messages"].is_array() {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                kept.lock().unwrap().push(body.clone());
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                for event in answer(&body) {
                    let _ = sock.write_all(format!("data: {event}\n\n").as_bytes());
                }
                let _ = sock.write_all(b"data: [DONE]\n\n");
            }
        });
        (url, asked)
    };
    let (first_url, first_asked) = start_server("alpha-1");
    let (second_url, second_asked) = start_server("harbour-30b");
    let place = Place::new().level("balanced");
    let lanes = format!(
        "[[lanes]]\nid = \"first\"\nlabel = \"First Alpha\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{first_url}\"\nmodel = \"alpha-1\"\n\
         [[lanes]]\nid = \"gpu-box\"\nlabel = \"Harbour on gpu-box\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{second_url}\"\nmodel = \"harbour-30b\"\n"
    );
    std::fs::write(place.at("data/eva.toml"), lanes).unwrap();

    for name in ["Harbour on gpu-box", "gpu-box", "harbour-30b"] {
        let before = second_asked.lock().unwrap().len();
        let out = run_eva_cmd(&mut place.eva(&["-p", "-m", name, "--no-web", "Reply OK"]));
        let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        assert!(out.status.success(), "{name}: {text}");
        assert_eq!(second_asked.lock().unwrap().len(), before + 1, "{name} did not reach second server: {text}");
        assert_eq!(second_asked.lock().unwrap().last().unwrap()["model"], "harbour-30b", "{name}");
    }
    assert!(first_asked.lock().unwrap().is_empty(), "first server should not have been asked: {:?}", first_asked.lock().unwrap());

    // Piped stdin without -p also resolves the model name.
    let before = second_asked.lock().unwrap().len();
    let mut piped = place.eva(&["-m", "Harbour on gpu-box", "--no-web", "Reply OK"]);
    piped.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = piped.spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"piped line\n").unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(out.status.success(), "piped: {text}");
    assert_eq!(second_asked.lock().unwrap().len(), before + 1, "piped: {text}");
    assert!(first_asked.lock().unwrap().is_empty(), "piped hit first server");

    // Unknown name fails cleanly without asking any server.
    let out = run_eva_cmd(&mut place.eva(&["-p", "-m", "does-not-exist", "--no-web", "Reply OK"]));
    let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(!out.status.success() && text.contains("No model called"), "unknown: {text}");
    assert!(first_asked.lock().unwrap().is_empty(), "unknown hit first server");
}

#[cfg(feature = "full")]
#[test]
fn memory_tools_work_in_eva_run_when_eva_answers_and_stay_closed_for_agents() {
    let (model, place) = (Model::start(), Place::new().level("balanced"));
    let data = place.at("data");
    let notes = Arc::new(Mutex::new(std::collections::BTreeMap::<String, String>::new()));
    let kept = Arc::clone(&notes);
    let data_str = data.display().to_string();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&listener, Duration::from_secs(60)) {
            let request = read_http_request(&mut sock);
            let first = request.lines().next().unwrap_or_default();
            let body_text = request.split_once("\r\n\r\n").map_or("", |(_, b)| b);
            let reply = if first.starts_with("GET /api/health ") {
                json!({ "service": "eva-d", "version": env!("CARGO_PKG_VERSION"), "status": "ok", "data_dir": data_str })
            } else if first.starts_with("POST /api/memory/patch ") {
                let parsed: Value = serde_json::from_str(body_text).unwrap_or_default();
                let key = parsed["key"].as_str().unwrap_or_default().to_string();
                let value = parsed["value"].as_str().unwrap_or_default().to_string();
                let mut map = kept.lock().unwrap();
                map.insert(key, value);
                let yaml: String = map.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
                json!({ "ok": true, "core_yaml": format!("<memory>\n{yaml}</memory>") })
            } else if first.starts_with("GET /api/memory/search") {
                let map = kept.lock().unwrap();
                let yaml: String = map.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
                json!({ "query": "badge", "results": [], "core_yaml": format!("<memory>\n{yaml}</memory>") })
            } else {
                json!({ "error": "not found" })
            }
            .to_string();
            let _ = write!(sock, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    std::fs::write(data.join("eva.toml"), format!("[server]\nbind = \"127.0.0.1:{port}\"\n")).unwrap();
    std::fs::write(data.join("secrets.env"), "EVA_API_BEARER_TOKEN=demo-memory-token-0001\n").unwrap();

    // 1. Plain `eva run` remembers without a question and a new run recalls it.
    let (ok, seen) = place.run(&model, &[&format!("call eva_memory_remember {}", json!({ "key": "badge", "value": "BADGE-7" }))]);
    assert!(ok, "{seen}");
    assert_eq!(notes.lock().unwrap().get("badge").map(String::as_str), Some("BADGE-7"), "{seen}");

    let (ok, seen) = place.run(&model, &[&format!("call eva_memory_search {}", json!({ "query": "badge" }))]);
    assert!(ok, "{seen}");
    let tool_msg = json!(model.asked().last().unwrap()["messages"]).to_string();
    assert!(tool_msg.contains("BADGE-7"), "{tool_msg}");
    let asked = model.asked().last().unwrap().clone();
    let system = asked["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("You are Eva") && system.contains("use eva_memory_search"), "{system}");
    // The first request has both tools, and what is never saved.
    let before = model.asked().len();
    place.run(&model, &["hello"]);
    let first = model.asked()[before].clone();
    let tools = first["tools"].to_string();
    assert!(["eva_memory_search", "eva_memory_remember"].iter().all(|name| tools.contains(&format!("\"name\":\"{name}\""))), "{tools}");
    assert!(first["messages"][0]["content"].as_str().unwrap().contains("never on your own, and never save passwords or keys"), "{first}");

    // 2. A program started by an agent gets no memory tools.
    let mut by_eva = place.running(&model, &["hello"]);
    let out = run_eva_cmd(by_eva.env("EVA_STARTED_BY_EVA", "1"));
    assert!(out.status.success());
    let agent_tools = model.asked().last().unwrap()["tools"].to_string();
    assert!(!agent_tools.contains("eva_memory_"), "agent must not get memory tools: {agent_tools}");

    // 3. Without a running Eva, no memory tools are offered and `eva batteries` says where memory works.
    let without = Place::new().level("balanced");
    let (ok, _) = without.run(&model, &["hello"]);
    assert!(ok);
    let plain_tools = model.asked().last().unwrap()["tools"].to_string();
    assert!(!plain_tools.contains("eva_memory_"), "{plain_tools}");
    let bat = run_eva_cmd(&mut without.eva(&["batteries"]));
    let bat_out = String::from_utf8_lossy(&bat.stdout);
    assert!(bat_out.contains("Memory") && bat_out.contains("missing"), "{bat_out}");
}

#[test]
fn settings_json_includes_full_access_and_programs_and_tracks_written_defaults() {
    let place = Place::new();
    let show_json = || -> Value {
        let out = run_eva_cmd(&mut place.eva(&["settings", "--json"]));
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).expect("valid settings JSON")
    };
    let show_plain = || -> String {
        let out = run_eva_cmd(&mut place.eva(&["settings"]));
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    let def = show_json();
    assert_eq!(def["full_access"]["understood"], json!({"value": false, "source": "default"}));
    assert_eq!(def["full_access"]["always"], json!({"value": false, "source": "default"}));
    assert_eq!(def["full_access"]["folders"], json!({"value": [], "source": "default"}));
    for key in ["before_step", "after_step", "when_done", "status_line"] {
        assert_eq!(def["programs"][key], json!({"value": null, "source": "default"}), "programs.{key}");
    }

    place.full_access(json!({ "understood": false, "always": true }));
    let out = run_eva_cmd(&mut place.eva(&["settings", "set", "programs.when_done", "echo hi"]));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));

    let set = show_json();
    assert_eq!(set["full_access"]["understood"], json!({"value": false, "source": "settings_file"}));
    assert_eq!(set["full_access"]["always"], json!({"value": true, "source": "settings_file"}));
    assert_eq!(set["programs"]["when_done"], json!({"value": "echo hi", "source": "settings_file"}));

    let plain = show_plain();
    let understood_line = plain.lines().find(|l| l.starts_with("full_access.understood")).expect("understood line");
    assert!(
        understood_line.contains("(settings file)") && !understood_line.contains("(default)"),
        "written no should not be (default): {understood_line}"
    );

    let unset = run_eva_cmd(&mut place.eva(&["settings", "unset", "full_access.understood"]));
    assert!(unset.status.success());
    let after_unset = show_json();
    assert_eq!(after_unset["full_access"]["understood"], json!({"value": false, "source": "default"}));

    // What stands in the file and nobody chose does not count, and is not shown as if it did.
    std::fs::remove_file(place.at("data/full-access.json")).unwrap();
    assert_eq!(show_json()["full_access"]["always"], json!({"value": false, "source": "settings_file"}));
    assert!(show_plain().contains("nobody chose that in Eva"));
}

#[test]
fn run_exit_codes_model_check_session_lock_failed_list_and_yolo_note() {
    let place = Place::new().level("balanced");

    // 1a. --thinking bogus exits with code 2 and names default.
    let bad_think = run_eva_cmd(&mut place.eva(&["run", "--thinking", "bogus", "hi"]));
    let think_err = String::from_utf8_lossy(&bad_think.stderr);
    assert_eq!(bad_think.status.code(), Some(2), "stderr: {think_err}");
    assert!(think_err.contains("default"), "stderr: {think_err}");

    // 1b. A picture for a model without vision exits with code 2 (both via /props and via server refusal).
    let png = place.at("demo-repo/red.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a\n\0red").unwrap();
    let png_str = png.to_string_lossy().into_owned();

    let blind_props_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let blind_props_url = format!("http://{}/v1", blind_props_listener.local_addr().unwrap());
    let props_chat_hits = Arc::new(Mutex::new(0usize));
    let props_hits_bg = Arc::clone(&props_chat_hits);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&blind_props_listener, Duration::from_secs(30)) {
            let req = read_http_request(&mut sock);
            if req.starts_with("GET /props ") {
                let body = r#"{"modalities":{"vision":false}}"#;
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            } else if req.starts_with("POST ") {
                *props_hits_bg.lock().unwrap() += 1;
                let body = r#"{"error":{"message":"image input is not supported"}}"#;
                let _ = sock.write_all(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            } else {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    let blind_props = run_eva_cmd(&mut place.eva(&["run", "--server", &blind_props_url, "--model", "demo-model", "--no-web", "--file", &png_str, "describe"]));
    let blind_props_err = String::from_utf8_lossy(&blind_props.stderr);
    assert_eq!(blind_props.status.code(), Some(2), "blind props stderr: {blind_props_err}");
    assert!(blind_props_err.contains("cannot see images"), "blind props stderr: {blind_props_err}");
    assert_eq!(*props_chat_hits.lock().unwrap(), 0, "should send nothing when /props says vision=false");

    let blind_http_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let blind_http_url = format!("http://{}/v1", blind_http_listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&blind_http_listener, Duration::from_secs(30)) {
            let req = read_http_request(&mut sock);
            if req.starts_with("POST ") {
                let body = r#"{"error":{"message":"image input is not supported - hint: provide the mmproj"}}"#;
                let _ = sock.write_all(format!("HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            } else {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    let blind_http = run_eva_cmd(&mut place.eva(&["run", "--server", &blind_http_url, "--model", "demo-model", "--no-web", "--file", &png_str, "describe"]));
    let blind_http_err = String::from_utf8_lossy(&blind_http.stderr);
    assert_eq!(blind_http.status.code(), Some(2), "blind http stderr: {blind_http_err}");
    assert!(blind_http_err.contains("cannot see images"), "blind http stderr: {blind_http_err}");

    // 2. --lane <local> --model <bogus> refuses instead of running and recording the bogus name.
    let lane_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let lane_url = format!("http://{}/v1", lane_listener.local_addr().unwrap());
    let lane_chat_hits = Arc::new(Mutex::new(0usize));
    let lane_hits_bg = Arc::clone(&lane_chat_hits);
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&lane_listener, Duration::from_secs(30)) {
            let req = read_http_request(&mut sock);
            if req.starts_with("GET /v1/models ") {
                let body = r#"{"object":"list","data":[{"id":"real-model","object":"model"}]}"#;
                let _ = sock.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            } else if req.starts_with("POST ") && req.contains("bogus-model-999") {
                *lane_hits_bg.lock().unwrap() += 1;
                let _ = sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OK\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
            } else {
                let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    std::fs::write(
        place.at("data/eva.toml"),
        format!("[[lanes]]\nid = \"demo-box\"\nlabel = \"Demo Box\"\nkind = \"openai\"\nenabled = true\nbase_url = \"{lane_url}\"\nmodel = \"real-model\"\n"),
    ).unwrap();
    let bogus_model = run_eva_cmd(&mut place.eva(&["run", "--lane", "demo-box", "--model", "bogus-model-999", "--no-web", "hi"]));
    let bogus_err = String::from_utf8_lossy(&bogus_model.stderr);
    assert!(!bogus_model.status.success(), "expected failure for bogus model on lane, stdout: {}", String::from_utf8_lossy(&bogus_model.stdout));
    assert!(bogus_err.contains("bogus-model-999") && bogus_err.contains("real-model"), "stderr: {bogus_err}");
    assert_eq!(*lane_chat_hits.lock().unwrap(), 0, "should not send chat completion for bogus model");

    // 3. Missing --session leaves no .lock file behind.
    let missing_sess = run_eva_cmd(&mut place.eva(&["run", "--session", "missing-lock-check", "--server", &blind_http_url, "--model", "demo-model", "hi"]));
    assert!(!missing_sess.status.success());
    assert!(!place.at("data/sessions/missing-lock-check.lock").exists(), "orphan lock in sessions/");
    assert!(!place.at("data/work-native/missing-lock-check.lock").exists(), "orphan lock in work-native/");

    // 4. Runs that failed before the first step (e.g. HTTP 404) do not stand in `eva sessions`.
    let fail_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let fail_url = format!("http://{}/v1", fail_listener.local_addr().unwrap());
    thread::spawn(move || {
        while let Some(mut sock) = accept_with_timeout(&fail_listener, Duration::from_secs(30)) {
            let _ = read_http_request(&mut sock);
            let body = r#"{"error":{"message":"model not found"}}"#;
            let _ = sock.write_all(format!("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        }
    });
    let failed_run = run_eva_cmd(&mut place.eva(&["run", "--json", "--server", &fail_url, "--model", "bogus-404", "--no-web", "hi"]));
    assert_eq!(failed_run.status.code(), Some(1));
    let failed_doc: Value = serde_json::from_slice(&failed_run.stdout).expect("valid error JSON");
    assert!(failed_doc["session_id"].is_null(), "0-step failed run should have no session_id: {failed_doc}");
    let sessions_out = run_eva_cmd(&mut place.eva(&["sessions", "--json"]));
    assert!(sessions_out.status.success(), "stderr: {}", String::from_utf8_lossy(&sessions_out.stderr));
    let sessions_doc: Value = serde_json::from_slice(&sessions_out.stdout).expect("valid sessions JSON");
    assert_eq!(sessions_doc["sessions"].as_array().unwrap().len(), 0, "failed 0-step runs must not stand in sessions: {sessions_doc}");

    // 5. `eva run --yolo` must not say "/ask ends it".
    place.full_access(json!({ "understood": true }));
    let model = Model::start();
    let (well, seen) = place.run(&model, &["--yolo", "hello"]);
    assert!(well, "{seen}");
    assert!(seen.contains("Full access") && !seen.contains("/ask ends it"), "eva run --yolo must not mention /ask:\n{seen}");
}

/// A script that starts Eva with this, in a shell of its own: the other tests would count as
/// programs beside her.
fn in_a_shell(place: &Place, model: &Model, before: &str, words: &str) -> Command {
    let line = format!("{before}\"{}\" run --server {} --model demo-model --no-web --json {words}", env!("CARGO_BIN_EXE_eva"), model.url);
    let script = place.at(if cfg!(windows) { "go.cmd" } else { "go.sh" });
    std::fs::write(&script, if cfg!(windows) { format!("@{line}\r\n@exit /b %ERRORLEVEL%\r\n") } else { format!("{line}\nexit $?\n") }).unwrap();
    let mut command = if cfg!(windows) { Command::new(&script) } else { Command::new("sh") };
    if !cfg!(windows) {
        command.arg(&script);
    }
    let alike = place.eva(&[]);
    command.current_dir(place.at("demo-repo"));
    for (name, value) in alike.get_envs() {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

/// A program that starts Eva often leaves her input open and never writes there.
#[test]
fn an_input_that_stays_open_does_not_hold_up_a_task() {
    let (model, place) = (Model::start(), Place::new().level("balanced"));
    let mut child = in_a_shell(&place, &model, "", "\"run git --version\"").spawn().unwrap();
    let open = child.stdin.take();
    let out = common::wait_child_with_timeout(child, Duration::from_secs(60));
    drop(open);
    let said = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("Nothing came through the pipe, so Eva goes on without it."), "{said}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!((report["tool_calls"].as_u64(), &report["refused"]), (Some(1), &json!([])), "{report}");
}

/// Such a program also starts several of them side by side. This test is one, and no shell joins them.
#[test]
fn a_program_beside_eva_that_no_shell_joined_to_her_does_not_hold_her_up() {
    let (model, place) = (Model::start(), Place::new());
    let mut sleeps = if cfg!(windows) { Command::new("ping") } else { Command::new("sleep") };
    sleeps.args(if cfg!(windows) { &["-n", "100", "127.0.0.1"][..] } else { &["100"] });
    let mut beside = sleeps.stdin(Stdio::null()).stdout(Stdio::null()).spawn().unwrap();
    let mut child = place.running(&model, &["--json", "hello"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let open = child.stdin.take();
    let out = common::wait_child_with_timeout(child, Duration::from_secs(60));
    drop(open);
    beside.kill().unwrap();
    beside.wait().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && said.contains("Nothing came through the pipe"), "{said}");
}

/// The first half of a line may take long before it writes, whatever the shell makes of the line.
#[cfg(unix)]
#[test]
fn what_a_slow_program_of_the_same_line_writes_is_waited_for() {
    let (model, place) = (Model::start(), Place::new());
    for before in ["(sleep 5; echo late words) | ", "(sleep 5; echo late words) | env "] {
        let out = common::wait_child_with_timeout(in_a_shell(&place, &model, before, "\"hello\"").spawn().unwrap(), Duration::from_secs(60));
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(model.asked().last().unwrap()["messages"].to_string().contains("late words"), "{before}");
    }
}

/// Another agent that is ended hard cannot stop Eva, and Eva ended hard cannot stop her commands.
#[cfg(unix)]
#[test]
fn what_was_started_ends_when_the_program_above_is_gone() {
    let (model, place) = (Model::start(), Place::new().level("turbo"));
    let ids = place.at("demo-repo/ids");
    std::fs::write(place.at("demo-repo/long.sh"), "sleep 100 & echo $$ $! > ids.new; mv ids.new ids; wait\n").unwrap();
    let lives = |id: &str| Command::new("kill").args(["-0", id]).stderr(Stdio::null()).status().unwrap().success();
    let ends = |id: &str| {
        let until = std::time::Instant::now() + Duration::from_secs(20);
        while lives(id) {
            assert!(std::time::Instant::now() < until, "{id} still runs");
            thread::sleep(Duration::from_millis(50));
        }
    };
    let begins = || {
        let _ = std::fs::remove_file(&ids);
        let child = place.running(&model, &["--json", "--allow", "all", "run sh long.sh"])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(30);
        while !ids.exists() {
            assert!(std::time::Instant::now() < until, "the command did not start");
            thread::sleep(Duration::from_millis(20));
        }
        (child, std::fs::read_to_string(&ids).unwrap())
    };

    let (mut eva, commands) = begins();
    eva.kill().unwrap();
    eva.wait().unwrap();
    commands.split_whitespace().for_each(ends);

    // Nobody reads the answer any more, as when the program that started her was ended.
    let (mut eva, commands) = begins();
    drop(eva.stdout.take());
    common::wait_child_with_timeout(eva, Duration::from_secs(30));
    commands.split_whitespace().for_each(ends);
}

/// The closed room of another agent lets Eva write where her chats are, and not next to it.
#[cfg(unix)]
#[test]
fn a_starter_kit_that_cannot_be_written_does_not_stop_a_run() {
    let (model, place) = (Model::start(), Place::new());
    std::fs::write(place.at("demo-repo/Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    // No folder can be made where a file stands.
    std::fs::write(place.at("data/kit-skills"), "").unwrap();
    let (well, seen) = place.run(&model, &["hello"]);
    assert!(well && seen.contains("You said: hello"), "{seen}");
    let (well, seen) = place.run(&model, &["--kits", "general", "hello"]);
    assert!(!well && seen.contains("kit"), "who asks for one is told: {seen}");
}

#[cfg(unix)]
#[test]
fn a_chat_that_could_not_be_saved_gets_no_id_to_go_on_with() {
    let (model, place) = (Model::start(), Place::new());
    let run = |place: &Place| {
        let out = run_eva_cmd(&mut place.running(&model, &["--json", "hello"]));
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        (serde_json::from_slice::<Value>(&out.stdout).unwrap(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (saved, _) = run(&place);
    assert!(saved["session_id"].is_string(), "{saved}");
    // Nothing can be written there, as in the closed room of another agent.
    let rights = |mode| std::fs::set_permissions(place.at("data/work-native"), std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    rights(0o500);
    let (unsaved, said) = run(&place);
    rights(0o700);
    assert!(unsaved["session_id"].is_null(), "{unsaved}");
    assert!(said.contains("This chat is not saved now"), "{said}");
}

#[test]
fn project_skills_from_usual_folders_reach_eva_run_without_giving_rights_or_leaving_the_project() {
    let (model, place) = (Model::start(), Place::new().level("safe"));
    let repo = place.at("demo-repo");
    let sub = repo.join("sub");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&sub).unwrap();

    let write_skill = |path: PathBuf, name: &str, extra_fm: &str, body: &str| {
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(
            path.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: Skill {name} for tests.\n{extra_fm}---\n{body}\n"),
        )
        .unwrap();
    };
    write_skill(repo.join(".claude/skills/greet"), "greet", "allowed-tools: Bash\n", "Say hi from claude.");
    write_skill(repo.join(".eva/skills/greet2"), "greet2", "", "Say hi from eva.");
    write_skill(repo.join(".agents/skills/greet3"), "greet3", "", "Say hi from agents.");
    // Oversized SKILL.md must be skipped.
    write_skill(repo.join(".claude/skills/huge"), "huge", "", &"x".repeat(70 * 1024));
    // Skill above the Git root must not be read.
    write_skill(place.at(".claude/skills/above"), "above", "", "Outside git root.");
    // Symlink escaping the project must not be followed.
    #[cfg(unix)]
    {
        let outside = place.at("outside-skill");
        write_skill(outside.clone(), "escaped", "", "Secret outside project.");
        std::os::unix::fs::symlink(&outside, repo.join(".claude/skills/escaped")).unwrap();
    }

    let mut command = place.running(&model, &[&format!("call read_skill {}", json!({ "name": "greet" }))]);
    command.current_dir(&sub);
    let out = run_eva_cmd(&mut command);
    let seen = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(out.status.success(), "{seen}");
    let asked = model.asked();
    let system = asked[0]["messages"][0].to_string();
    for expected in ["greet", "greet2", "greet3"] {
        assert!(system.contains(expected), "missing {expected} in system prompt:\n{system}");
    }
    for forbidden in ["huge", "above", "escaped"] {
        assert!(!system.contains(forbidden), "unexpected {forbidden} in system prompt:\n{system}");
    }
    let second = json!(asked.last().unwrap()["messages"]).to_string();
    assert!(second.contains("Say hi from claude."), "{second}");

    // Front matter like `allowed-tools: Bash` grants no permission to run commands in Safe mode.
    let mut cmd_run = place.running(&model, &["run echo should-not-run"]);
    cmd_run.current_dir(&sub);
    let _ = run_eva_cmd(&mut cmd_run);
    let tool_reply = json!(model.asked().last().unwrap()["messages"].as_array().unwrap().last().unwrap()).to_string();
    assert!(tool_reply.contains("not allowed") || tool_reply.contains("Refused"), "{tool_reply}");
}
