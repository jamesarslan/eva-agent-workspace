//! `eva history --all`: the sessions of every folder of a made-up home.
mod common;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, UNIX_EPOCH};

use common::run_eva_cmd;
use serde_json::{json, Value};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Scratch {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("eva-history-all-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("home")).unwrap();
        Self(fs::canonicalize(&root).unwrap())
    }

    fn claude(&self, number: u64, folder: &Path, said: &str) -> String {
        let session = format!("{number:08x}-1111-4111-8111-111111111111");
        let name: String = folder.to_str().unwrap().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let place = self.0.join("home/.claude/projects").join(name);
        fs::create_dir_all(&place).unwrap();
        let row = json!({"type": "user", "cwd": folder, "timestamp": "2026-12-01T09:00:00Z", "message": {"role": "user", "content": said}});
        let file = place.join(format!("{session}.jsonl"));
        fs::write(&file, format!("{row}\n")).unwrap();
        let at = UNIX_EPOCH + Duration::from_secs(1_795_000_000 + number);
        File::options().append(true).open(file).unwrap().set_modified(at).unwrap();
        session
    }

    fn eva(&self, args: &[&str]) -> Output {
        let home = self.0.join("home");
        run_eva_cmd(
            Command::new(env!("CARGO_BIN_EXE_eva")).env_remove("EVA_STARTED_BY_EVA")
                .args(args)
                .current_dir(&self.0)
                .env("HOME", &home)
                .env("USERPROFILE", &home)
                .env("EVA_HOME", self.0.join("eva"))
                .env_remove("CLAUDE_CONFIG_DIR")
                .env("EVA_NO_FIXED_PATHS", "1")
                .env("NO_COLOR", "1"),
        )
    }

    fn said(&self, args: &[&str]) -> String {
        let out = self.eva(args);
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }
}

#[test]
fn history_shows_every_folder_with_words_and_pages() {
    let s = Scratch::new();
    let (repo, shop, gone) = (s.0.join("demo-repo"), s.0.join("shop"), s.0.join("gone"));
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&shop).unwrap();
    s.claude(1, &repo, "Fix the build");
    let second = s.claude(2, &shop, "Fix the basket");
    let third = s.claude(3, &gone, "Write the notes");

    let all = s.said(&["history", "--all"]);
    let at = |text: &str| all.find(text).unwrap_or_else(|| panic!("{text} is not in {all}"));
    assert!(at("Write the notes") < at("Fix the basket") && at("Fix the basket") < at("Fix the build"));
    assert!(all.contains(shop.to_str().unwrap()) && !all.contains("Show earlier ones"));
    assert!(all.contains("Claude Code  2026-11-1") && !all.contains("2026-12-01"), "the last use, not the start: {all}");

    let page = s.said(&["history", "--all", "--limit", "2"]);
    let next = page.split("--before ").nth(1).unwrap().trim();
    assert!(!page.contains("Fix the build"));
    let rest = s.said(&["history", "--all", "--limit", "2", "--before", next]);
    assert!(rest.contains("Fix the build") && !rest.contains("Fix the basket"), "{rest}");

    let found: Value = serde_json::from_str(&s.said(&["history", "list", "--all", "--words", "fix shop", "--json"])).unwrap();
    assert_eq!(found["sessions"].as_array().unwrap().len(), 1);
    assert_eq!((&found["sessions"][0]["folder"], &found["sessions"][0]["running"]), (&json!(shop), &json!(false)));
    assert_eq!(s.said(&["history", "--all", "--words", "pelican"]), "No session fits. Eva looked at the newest 400 of each program.\n");

    // Found from any folder, also when its own is gone.
    assert!(s.said(&["history", "show", &third]).contains("Write the notes"));
    let resume = s.eva(&["history", "resume", &second]);
    assert_eq!(String::from_utf8(resume.stdout).unwrap(), format!("claude --resume {second}\n"));
    assert_eq!(String::from_utf8(resume.stderr).unwrap(), format!("Run this in {}\n", shop.display()));
    assert!(!s.eva(&["history", "show", &second, "--folder", repo.to_str().unwrap()]).status.success());

    // This test stands in for the program that has the session open.
    #[cfg(unix)]
    {
        let me = std::process::id();
        fs::create_dir_all(s.0.join("home/.claude/sessions")).unwrap();
        fs::write(s.0.join(format!("home/.claude/sessions/{me}.json")), json!({"pid": me, "sessionId": second}).to_string()).unwrap();
        let line = s.said(&["history", "--all"]).lines().find(|line| line.contains("Fix the basket")).unwrap().to_owned();
        assert!(line.ends_with("  Running"), "{line}");
        let refused = s.eva(&["history", "resume", &second]);
        assert!(!refused.status.success() && refused.stdout.is_empty());
        let why = String::from_utf8(refused.stderr).unwrap();
        assert!(why.starts_with("This session is still open in Claude Code. Go on there, or start a new chat with its history. For that: eva history carry "), "{why}");
        let carried = s.said(&["history", "carry", &second]);
        assert!(carried.contains("Claude Code still has it open.") && carried.contains("eva chat --session carry-"), "{carried}");
    }
}
