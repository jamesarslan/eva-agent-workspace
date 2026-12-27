//! `eva run` with the ChatGPT sign-in that Codex has. A made-up `codex` answers.
#![cfg(unix)]

mod common;

use common::run_eva_cmd;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

/// A home folder with a made-up Codex.
struct Desk {
    path: PathBuf,
    codex: PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

impl Desk {
    fn new(name: &str) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("eva-cli-test-{name}-{}-{now}", std::process::id()));
        let programs = path.join("programs");
        fs::create_dir_all(&programs).unwrap();
        fs::create_dir_all(path.join("eva-home")).unwrap();
        let codex = programs.join("codex");
        fs::write(&codex, include_str!("../../eva-model-codex/tests/fixtures/codex.sh")).unwrap();
        fs::set_permissions(&codex, fs::Permissions::from_mode(0o700)).unwrap();
        Self { path, codex }
    }

    fn eva(&self, args: &[&str]) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.codex.parent().unwrap().display());
        run_eva_cmd(
            Command::new(env!("CARGO_BIN_EXE_eva")).env_remove("EVA_STARTED_BY_EVA")
                .args(args)
                .current_dir(&self.path)
                .env("PATH", path)
                .env("HOME", &self.path)
                .env("USERPROFILE", &self.path)
                .env("EVA_HOME", self.path.join("eva-home"))
                .env("EVA_NO_FIXED_PATHS", "1")
                .env("NO_COLOR", "1")
                .env_remove("EVA_STARTED_BY_EVA"),
        )
    }

    fn report(&self, args: &[&str]) -> Value {
        let out = self.eva(args);
        assert!(out.status.success(), "{args:?}: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        serde_json::from_slice(&out.stdout).unwrap()
    }

    /// The model and the level of the last question.
    fn asked(&self) -> (String, String) {
        let lines = fs::read_to_string(self.codex.with_file_name("asked")).unwrap();
        let last: Value = serde_json::from_str(lines.lines().last().unwrap()).unwrap();
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        (text(&last[0]["params"]["model"]), text(&last[1]["params"]["effort"]))
    }
}

fn pair(model: &str, level: &str) -> (String, String) {
    (model.into(), level.into())
}

#[test]
fn eva_run_uses_a_chatgpt_sign_in_and_a_chat_goes_on_with_it() {
    let desk = Desk::new("account-run");
    let report = desk.report(&["run", "--json", "--account", "chatgpt", "--thinking", "high", "Hello"]);
    assert_eq!(report["answer"], "A made-up answer.");
    // Nobody chose a model, so it is the one that Codex names.
    assert_eq!((&report["model"], &report["thinking"]["level"]), (&"demo-large".into(), &"high".into()));
    assert_eq!(desk.asked(), pair("demo-large", "high"));

    desk.report(&["run", "--json", "--continue", "And then?"]);
    assert_eq!(desk.asked(), pair("demo-large", "high"));
    // The other model has no such level.
    let report = desk.report(&["run", "--json", "--continue", "--model", "demo-small", "And then?"]);
    assert_eq!((&report["model"], &report["thinking"]["instead_of"]), (&"demo-small".into(), &"high".into()));
    assert_eq!(desk.asked(), pair("demo-small", "low"));

    // Who hands work over reads there which model it is, and that it is none at home.
    let said = desk.eva(&["run", "--json", "--account", "chatgpt", "Hello"]).stderr;
    assert!(String::from_utf8_lossy(&said).contains("The model is demo-large, through your ChatGPT plan."), "{}", String::from_utf8_lossy(&said));

    let sessions = desk.eva(&["sessions", "--json"]);
    assert!(String::from_utf8_lossy(&sessions.stdout).contains("\"chatgpt\""));
}

#[test]
fn a_model_order_can_hold_a_chatgpt_sign_in() {
    let desk = Desk::new("account-lane");
    let lane = format!("[[lanes]]\nid = \"plan\"\nkind = \"codex\"\nbin = \"{}\"\nmodel = \"demo-small\"\n", desk.codex.display());
    fs::write(desk.path.join("eva-home/eva.toml"), lane).unwrap();
    desk.report(&["run", "--json", "Hello"]);
    assert_eq!(desk.asked().0, "demo-small");
    desk.report(&["run", "--json", "--lane", "plan", "--model", "demo-large", "Hello"]);
    assert_eq!(desk.asked().0, "demo-large");
}

#[test]
fn a_sign_in_that_cannot_answer_says_what_to_do() {
    let desk = Desk::new("account-trouble");
    let error = |args: &[&str]| {
        let out = desk.eva(&[&["run"], args, &["Hello"]].concat());
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let (_, said) = error(&["--account", "chatgpt", "--model", "demo-unknown"]);
    assert!(said.contains("Choose one of: demo-large, demo-small."), "{said}");
    let (_, said) = error(&["--account", "Office"]);
    #[cfg(feature = "full")]
    assert!(said.contains("Start Eva to use the account \"Office\""), "{said}");
    #[cfg(not(feature = "full"))]
    assert!(said.contains("Could not find the account \"Office\""), "{said}");
    fs::remove_file(&desk.codex).unwrap();
    let (code, said) = error(&["--account", "chatgpt"]);
    assert!(code == Some(3) && said.contains("Install Codex"), "{said}");
}

/// Eva asks the programs and never opens what they keep. A read of such a file would wait for
/// ever at a pipe, and fail at a file without rights.
#[test]
fn nobody_opens_the_sign_in_files_of_a_program() {
    for pipes in [true, false] {
        let desk = Desk::new("account-closed");
        fs::write(desk.path.join("eva-home/eva.toml"), "[server]\nbind = \"127.0.0.1:1\"\n").unwrap();
        for (name, says) in [("claude", "echo '{\"loggedIn\": true, \"email\": \"person@example.com\"}'"), ("agy", "echo 'Not signed in' >&2; exit 1")] {
            let program = desk.codex.with_file_name(name);
            fs::write(&program, format!("#!/bin/sh\n{says}\n")).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        }
        for file in [".codex/auth.json", ".claude/.credentials.json", ".claude.json", ".gemini/oauth_creds.json", ".config/gcloud/credentials.db", ".config/gcloud/application_default_credentials.json"] {
            let file = desk.path.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            if pipes {
                assert!(Command::new("mkfifo").arg(&file).status().unwrap().success());
            } else {
                fs::write(&file, "made-up-token").unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
            }
        }
        let list = desk.report(&["login", "--list", "--json"]);
        let state = |id: &str| list["sign_ins"].as_array().unwrap().iter().find(|one| one["id"] == id).map(|one| (one["ready"].clone(), one["state"].clone())).unwrap();
        assert_eq!(state("chatgpt").0, true, "{list}");
        assert_eq!(state("claude"), (true.into(), "signed in".into()));
        assert_eq!(state("antigravity").0, false);
        assert!(!list.to_string().contains("person@example.com") && !list.to_string().contains("made-up-token"), "{list}");
        assert_eq!(desk.report(&["run", "--json", "--account", "chatgpt", "Hello"])["answer"], "A made-up answer.");
    }
}
