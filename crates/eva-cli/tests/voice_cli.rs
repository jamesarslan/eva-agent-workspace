#![cfg(feature = "full")]
//! `eva voice setup` as the real program: a person can start it, and Eva and her agents cannot.

mod common;

use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::process::{Command, Output};
use std::sync::mpsc;
use std::thread;

use serde_json::{json, Value};

/// A stand-in Eva whose speech setup is over at once. Nothing is downloaded. Tells each request
/// that is not the question who she is.
fn stand_in() -> (u16, mpsc::Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tell, asked) = mpsc::channel();
    let all: Value = serde_json::from_str(include_str!("../../eva-voice/fixtures/http.json")).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let request = common::read_http_request(&mut stream);
            let line = request.lines().next().unwrap_or_default().trim_end_matches(" HTTP/1.1").to_string();
            let body = match line.as_str() {
                "GET /api/health" => json!({ "service": "eva-d", "version": env!("CARGO_PKG_VERSION"), "status": "ok" }),
                "GET /api/voice" => all["status"]["offer"].clone(),
                _ => all["status"]["ready"].clone(),
            }
            .to_string();
            if line != "GET /api/health" {
                let _ = tell.send(line);
            }
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    (port, asked)
}

fn eva_voice(home: &std::path::Path, by_eva: bool) -> Output {
    let mut eva = Command::new(env!("CARGO_BIN_EXE_eva"));
    eva.args(["voice", "setup", "--yes"])
        .env("HOME", home.join("home"))
        .env("USERPROFILE", home.join("home"))
        .env("EVA_HOME", home.join("eva-home"))
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env_remove("EVA_STARTED_BY_EVA");
    if by_eva {
        eva.env("EVA_STARTED_BY_EVA", "1");
    }
    common::run_eva_cmd(&mut eva)
}

/// The program marks what it starts as started by Eva. In 0.25.0 it then read its own mark, and
/// refused every person.
#[test]
fn a_person_sets_up_speech_and_a_job_of_eva_does_not() {
    let scratch = tempfile::tempdir().unwrap();
    let (port, asked) = stand_in();
    for folder in ["home", "eva-home"] {
        fs::create_dir_all(scratch.path().join(folder)).unwrap();
    }
    fs::write(scratch.path().join("eva-home/eva.toml"), format!("[server]\nbind = \"127.0.0.1:{port}\"\n")).unwrap();
    fs::write(scratch.path().join("eva-home/secrets.env"), "EVA_API_BEARER_TOKEN=demo-voice-token-4242\n").unwrap();

    let refused = eva_voice(scratch.path(), true);
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success() && said.contains("needs a person at this computer"), "{said}");
    assert!(asked.try_recv().is_err(), "nothing was asked");

    let done = eva_voice(scratch.path(), false);
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success() && said.contains("Eva writes down what you say on gpu-box."), "{said}{}", String::from_utf8_lossy(&done.stderr));
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), ["GET /api/voice", "POST /api/voice/setup"]);
}

fn eva_batteries(home: &std::path::Path, args: &[&str]) -> Output {
    let mut eva = Command::new(env!("CARGO_BIN_EXE_eva"));
    eva.args(args)
        .env("HOME", home.join("home"))
        .env("USERPROFILE", home.join("home"))
        .env("EVA_HOME", home.join("eva-home"))
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        .env_remove("EVA_STARTED_BY_EVA");
    common::run_eva_cmd(&mut eva)
}

fn seed_speech(data: &std::path::Path) {
    let speech = data.join("speech");
    fs::create_dir_all(speech.join("engine")).unwrap();
    fs::create_dir_all(speech.join("transcribe-native-0.6.0-macos-arm64-metal")).unwrap();
    fs::write(speech.join("cohere-transcribe-2.0-Q5_K_M.gguf"), b"model").unwrap();
    fs::write(speech.join("transcribe-native-0.6.0-macos-arm64-metal/libtranscribe.dylib"), b"lib").unwrap();
    fs::write(speech.join("ggml-large-v3-turbo-q5_0.bin"), b"whisper").unwrap();
    fs::write(speech.join("engine/whisper-server"), b"bin").unwrap();
}

#[test]
fn batteries_remove_voice_stops_helper_through_eva_and_clears_speech_files() {
    // 1. Running Eva supports DELETE /api/voice: stops helper first, then clears all speech files even with empty batteries.json.
    let scratch = tempfile::tempdir().unwrap();
    let data = scratch.path().join("eva-home");
    for folder in ["home", "eva-home/run"] {
        fs::create_dir_all(scratch.path().join(folder)).unwrap();
    }
    seed_speech(&data);
    fs::write(data.join("batteries.json"), r#"{"brought":{}}"#).unwrap();
    let record = data.join("run/speech-english.json");
    fs::write(&record, r#"{"pid":1,"start":"demo"}"#).unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tell, asked) = mpsc::channel();
    let data_str = data.display().to_string();
    let rec_for_server = record.clone();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let request = common::read_http_request(&mut stream);
            let line = request.lines().next().unwrap_or_default().trim_end_matches(" HTTP/1.1").to_string();
            if line == "GET /api/health" {
                let body = json!({ "service": "eva-d", "version": env!("CARGO_PKG_VERSION"), "status": "ok", "data_dir": data_str }).to_string();
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            } else if line == "DELETE /api/voice" {
                let _ = fs::remove_file(&rec_for_server);
                let _ = tell.send(line);
                let _ = write!(stream, "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            } else {
                let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    fs::write(data.join("eva.toml"), format!("[server]\nbind = \"127.0.0.1:{port}\"\n")).unwrap();
    fs::write(data.join("secrets.env"), "EVA_API_BEARER_TOKEN=demo-voice-token-4242\n").unwrap();

    let done = eva_batteries(scratch.path(), &["batteries", "remove", "all", "--yes"]);
    let out = format!("{}{}", String::from_utf8_lossy(&done.stdout), String::from_utf8_lossy(&done.stderr));
    assert!(done.status.success(), "{out}");
    assert_eq!(asked.try_iter().collect::<Vec<_>>(), ["DELETE /api/voice"]);
    assert!(!data.join("speech").exists(), "speech folder should be gone after remove all");
    assert!(!record.exists());

    // 2. Older running Eva rejects DELETE /api/voice (405) while holding the helper: refuse and name `eva service stop`.
    let scratch2 = tempfile::tempdir().unwrap();
    let data2 = scratch2.path().join("eva-home");
    for folder in ["home", "eva-home/run"] {
        fs::create_dir_all(scratch2.path().join(folder)).unwrap();
    }
    seed_speech(&data2);
    fs::write(data2.join("run/speech-english.json"), r#"{"pid":1,"start":"demo"}"#).unwrap();
    let listener2 = TcpListener::bind("127.0.0.1:0").unwrap();
    let port2 = listener2.local_addr().unwrap().port();
    let data2_str = data2.display().to_string();
    thread::spawn(move || {
        for mut stream in listener2.incoming().flatten() {
            let request = common::read_http_request(&mut stream);
            let line = request.lines().next().unwrap_or_default().trim_end_matches(" HTTP/1.1").to_string();
            if line == "GET /api/health" {
                let body = json!({ "service": "eva-d", "version": env!("CARGO_PKG_VERSION"), "status": "ok", "data_dir": data2_str }).to_string();
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            } else {
                let _ = write!(stream, "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            }
        }
    });
    fs::write(data2.join("eva.toml"), format!("[server]\nbind = \"127.0.0.1:{port2}\"\n")).unwrap();
    fs::write(data2.join("secrets.env"), "EVA_API_BEARER_TOKEN=demo-voice-token-4242\n").unwrap();

    let held = eva_batteries(scratch2.path(), &["batteries", "remove", "voice", "--yes"]);
    let held_out = format!("{}{}", String::from_utf8_lossy(&held.stdout), String::from_utf8_lossy(&held.stderr));
    assert!(!held.status.success(), "{held_out}");
    assert!(held_out.contains("eva service stop"), "expected command to stop Eva:\n{held_out}");
    assert!(data2.join("speech/cohere-transcribe-2.0-Q5_K_M.gguf").is_file(), "do not unlink while Eva still holds helper");

    // 3. Without a running Eva, remove voice clears Eva's speech files and keeps unrelated files.
    let scratch3 = tempfile::tempdir().unwrap();
    let data3 = scratch3.path().join("eva-home");
    for folder in ["home", "eva-home"] {
        fs::create_dir_all(scratch3.path().join(folder)).unwrap();
    }
    seed_speech(&data3);
    fs::write(data3.join("speech/own-notes.txt"), b"keep").unwrap();
    let offline = eva_batteries(scratch3.path(), &["batteries", "remove", "voice", "--yes"]);
    let offline_out = format!("{}{}", String::from_utf8_lossy(&offline.stdout), String::from_utf8_lossy(&offline.stderr));
    assert!(offline.status.success(), "{offline_out}");
    assert!(!data3.join("speech/cohere-transcribe-2.0-Q5_K_M.gguf").exists());
    assert!(!data3.join("speech/transcribe-native-0.6.0-macos-arm64-metal").exists());
    assert!(data3.join("speech/own-notes.txt").is_file(), "unrelated files stay");
}
