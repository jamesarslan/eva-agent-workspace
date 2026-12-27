#![cfg(feature = "full")]
//! End-to-end tests for `eva setup`, `eva open`, updated `machines`/`plugins`/`settings`,
//! grouped `--help`, `--json`, and broken-pipe handling.

mod common;

#[cfg(unix)]
use common::write_fake_executable;
use common::{
    accept_with_timeout, prepend_path, run_eva_cmd, wait_child_with_timeout,
    DEFAULT_ACCEPT_TIMEOUT, DEFAULT_CMD_TIMEOUT,
};

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "eva-cli-setup-test-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create scratch dir");
        fs::create_dir_all(path.join("home")).expect("create scratch home");
        fs::create_dir_all(path.join("eva-home")).expect("create scratch eva home");
        Self { path }
    }

    fn home(&self) -> PathBuf {
        self.path.join("home")
    }

    fn eva_home(&self) -> PathBuf {
        self.path.join("eva-home")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn eva_bin() -> &'static str {
    env!("CARGO_BIN_EXE_eva")
}

fn expected_cli(scratch: &ScratchDir, args: &str) -> String {
    if cfg!(windows) {
        let home = eva_machines::win_quote(&scratch.eva_home().to_string_lossy()).unwrap();
        let exe = eva_machines::win_quote(eva_bin()).unwrap();
        format!("$env:EVA_HOME={home}; & {exe} {args}")
    } else {
        // The program under test is not on the PATH, so setup names it with its whole path.
        format!("EVA_HOME={} {} {args}", scratch.eva_home().display(), eva_bin())
    }
}

fn eva_cmd(args: &[&str], scratch: &ScratchDir) -> Command {
    let mut cmd = Command::new(eva_bin());
    cmd.env_remove("EVA_STARTED_BY_EVA").args(args)
        .env("HOME", scratch.home())
        .env("USERPROFILE", scratch.home())
        .env("EVA_HOME", scratch.eva_home())
        .env("EVA_NO_FIXED_PATHS", "1")
        .env("NO_COLOR", "1")
        // The suite itself may be run by a worker Eva started; the tests act as a person.
        .env_remove("EVA_STARTED_BY_EVA");
    cmd
}

fn run_eva(args: &[&str], scratch: &ScratchDir) -> Output {
    run_eva_cmd(&mut eva_cmd(args, scratch))
}

#[cfg(unix)]
fn write_executable(path: &Path, script: &str) {
    use std::os::unix::fs::PermissionsExt;
    fs::write(path, script).expect("write script");
    let mut perms = fs::metadata(path).expect("stat script").permissions();
    perms.set_mode(0o755);
    fs::set_permissions(path, perms).expect("chmod script");
}

fn write_fake_opener(bin_dir: &Path, opened_file: &Path) {
    #[cfg(target_os = "macos")]
    {
        write_executable(
            &bin_dir.join("open"),
            &format!("#!/bin/sh\nprintf '%s' \"$1\" > \"{}\"\n", opened_file.display()),
        );
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        write_executable(
            &bin_dir.join("xdg-open"),
            &format!("#!/bin/sh\nprintf '%s' \"$1\" > \"{}\"\n", opened_file.display()),
        );
    }
    #[cfg(windows)]
    {
        fs::write(
            bin_dir.join("rundll32.target"),
            opened_file.to_string_lossy().as_bytes(),
        )
        .expect("write fake rundll32 target");
        common::write_rust_fake_exe(
            bin_dir,
            "rundll32",
            "fake-win-opener",
            r#"
fn main() {
    let exe = std::env::current_exe().unwrap();
    let dest = std::fs::read_to_string(exe.with_extension("target")).unwrap();
    let args: Vec<String> = std::env::args().collect();
    if let Some(url) = args.last() {
        std::fs::write(dest.trim(), url.as_bytes()).unwrap();
    }
}
"#,
        );
    }
}

fn write_fake_app_browser(bin_dir: &Path, captured_args: &Path) {
    #[cfg(unix)]
    {
        write_executable(
            &bin_dir.join("chromium"),
            &format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\n",
                captured_args.display()
            ),
        );
    }
    #[cfg(windows)]
    {
        fs::write(
            bin_dir.join("chromium.target"),
            captured_args.to_string_lossy().as_bytes(),
        )
        .expect("write fake chromium target");
        common::write_rust_fake_exe(
            bin_dir,
            "chromium",
            "fake-win-app-browser",
            r#"
fn main() {
    let exe = std::env::current_exe().unwrap();
    let dest = std::fs::read_to_string(exe.with_extension("target")).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::fs::write(dest.trim(), format!("{}\n", args.join("\n"))).unwrap();
}
"#,
        );
    }
}

fn parse_help_commands(help_output: &str) -> std::collections::BTreeSet<String> {
    let mut cmds = std::collections::BTreeSet::new();
    for line in help_output.lines() {
        if line.trim_end() == "Options:" {
            break;
        }
        // Indented command lines look like: "  lanes       List, add, ..."
        if !line.starts_with("  ") || line.starts_with("   ") {
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with('-') || trimmed.is_empty() {
            continue;
        }
        let Some(first) = trimmed.split_whitespace().next() else {
            continue;
        };
        if first
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            cmds.insert(first.to_string());
        }
    }
    cmds
}

fn parse_subcommand_help_commands(help_output: &str) -> std::collections::BTreeSet<String> {
    let mut cmds = std::collections::BTreeSet::new();
    let mut in_commands = false;
    for line in help_output.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end == "Commands:" {
            in_commands = true;
            continue;
        }
        if in_commands {
            if !line.starts_with("  ") {
                if !trimmed_end.is_empty() {
                    in_commands = false;
                }
                continue;
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with('-') || trimmed.is_empty() {
                continue;
            }
            if let Some(first) = trimmed.split_whitespace().next() {
                if first
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                {
                    cmds.insert(first.to_string());
                }
            }
        }
    }
    cmds
}

fn extract_first_steps_copy_commands(js: &str) -> Vec<String> {
    let mut commands = Vec::new();
    for line in js.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("command:") {
            let rest = rest.trim();
            if let Some(quoted) = rest.strip_prefix('"') {
                if let Some(end) = quoted.find('"') {
                    commands.push(quoted[..end].to_string());
                }
            }
        }
        if let Some(idx) = trimmed.find("commandBox(\"") {
            let after = &trimmed[idx + "commandBox(\"".len()..];
            if let Some(end) = after.find('"') {
                commands.push(after[..end].to_string());
            }
        }
    }
    commands
}

#[test]
fn first_steps_copy_commands_match_eva_help() {
    let scratch = ScratchDir::new("first-steps-help");
    let out = run_eva(&["--help"], &scratch);
    assert!(
        out.status.success(),
        "eva --help failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let help_text = String::from_utf8_lossy(&out.stdout);
    let top_commands = parse_help_commands(&help_text);
    assert!(
        !top_commands.is_empty(),
        "failed to parse top-level commands from eva --help:\n{help_text}"
    );

    let js = include_str!("../../eva-web/web/ui/view-first-steps.js");
    let offered = extract_first_steps_copy_commands(js);
    assert!(
        !offered.is_empty(),
        "expected at least one copyable command in view-first-steps.js"
    );

    for cmd_line in &offered {
        let tokens: Vec<&str> = cmd_line.split_whitespace().collect();
        assert!(
            tokens.len() >= 2 && tokens[0] == "eva",
            "First steps copy command `{cmd_line}` must start with `eva <command>`"
        );
        let top = tokens[1];
        assert!(
            top_commands.contains(top),
            "First steps copy command `{cmd_line}` uses unknown eva command `{top}`; real commands from `eva --help`: {top_commands:?}"
        );
        if let Some(&sub) = tokens.get(2) {
            if !sub.starts_with('-') && !sub.starts_with('<') {
                let sub_out = run_eva(&[top, "--help"], &scratch);
                assert!(
                    sub_out.status.success(),
                    "eva {top} --help failed: {}",
                    String::from_utf8_lossy(&sub_out.stderr)
                );
                let sub_help = String::from_utf8_lossy(&sub_out.stdout);
                let sub_commands = parse_subcommand_help_commands(&sub_help);
                assert!(
                    sub_commands.contains(sub),
                    "First steps copy command `{cmd_line}` uses unknown subcommand `{sub}` for `eva {top}`; real subcommands: {sub_commands:?}"
                );
            }
        }
    }
}

#[test]
fn top_level_help_has_one_sentence_about_and_three_level_headings() {
    let scratch = ScratchDir::new("help-grouped");
    for flag in ["--help", "-h"] {
        let out = run_eva(&[flag], &scratch);
        assert!(
            out.status.success(),
            "{flag} stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        let first_line = stdout.lines().next().unwrap_or("");
        assert!(
            first_line.contains("Eva is") && first_line.ends_with('.'),
            "first line should describe Eva in one sentence, got: {first_line}"
        );

        let chat_pos = stdout
            .find("Chat (start here):")
            .expect("Chat (start here): heading");
        let more_pos = stdout
            .find("More (work and automation):")
            .expect("More (work and automation): heading");
        let build_pos = stdout
            .find("Build (tune and manage):")
            .expect("Build (tune and manage): heading");
        assert!(
            chat_pos < more_pos && more_pos < build_pos,
            "level headings should appear in Chat -> More -> Build order:\n{stdout}"
        );

        assert!(
            stdout.contains("Run 'eva help all' for the complete command reference."),
            "missing eva help all footer hint:\n{stdout}"
        );

        for sub in [
            "chat", "setup", "open", "phone", "connect", "doctor", "templates", "packs", "plugins", "routines", "run",
            "factory", "machines", "look", "kits", "sessions", "history", "import", "lanes",
            "serve", "service", "settings", "models", "endpoints", "recommend", "engines",
            "hardware", "update", "shortcut", "version", "help", "--json",
        ] {
            assert!(
                stdout.contains(sub),
                "missing subcommand '{sub}' in {flag} output:\n{stdout}"
            );
        }

        let lower = stdout.to_ascii_lowercase();
        for jargon in ["harness", "tier"] {
            assert!(
                !lower.contains(jargon),
                "top-level {flag} output should not use '{jargon}' jargon:\n{stdout}"
            );
        }

        // Exactly one empty line between Usage: and Start:, before Chat (start here):
        let lines: Vec<&str> = stdout.lines().collect();
        let usage_idx = lines
            .iter()
            .position(|l| l.starts_with("Usage:"))
            .expect("Usage: line");
        let start_idx = lines
            .iter()
            .position(|l| *l == "Start:")
            .expect("Start: line");
        let chat_idx = lines
            .iter()
            .position(|l| *l == "Chat (start here):")
            .expect("Chat (start here): line");
        assert_eq!(
            start_idx - usage_idx,
            2,
            "expected exactly one empty line between Usage: and Start:, got:\n{stdout}"
        );
        assert!(
            lines[usage_idx + 1].is_empty(),
            "expected blank separator line between Usage: and Start:"
        );
        assert!(start_idx < chat_idx, "Start: should appear before Chat (start here):\n{stdout}");
    }
}

#[test]
fn help_all_lists_every_subcommand_across_three_groups() {
    let scratch = ScratchDir::new("help-all");
    let out = run_eva(&["help", "all"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);

    let chat_pos = stdout
        .find("Chat (start here):")
        .expect("Chat (start here): heading");
    let more_pos = stdout
        .find("More (work and automation):")
        .expect("More (work and automation): heading");
    let build_pos = stdout
        .find("Build (tune and manage):")
        .expect("Build (tune and manage): heading");
    assert!(
        chat_pos < more_pos && more_pos < build_pos,
        "level headings should appear in Chat -> More -> Build order:\n{stdout}"
    );

    for sub in [
        "chat",
        "setup",
        "open",
        "phone",
        "connect",
        "doctor",
        "templates",
        "packs",
        "plugins",
        "routines",
        "run",
        "factory",
        "machines",
        "look",
        "kits",
        "sessions",
        "history",
        "import",
        "lanes",
        "serve",
        "service",
        "settings",
        "models",
        "endpoints",
        "recommend",
        "engines",
        "hardware",
        "update",
        "shortcut",
        "version",
        "help",
    ] {
        assert!(
            stdout.contains(&format!("  {sub} ")),
            "missing subcommand '{sub}' in `eva help all`:\n{stdout}"
        );
    }
}

#[test]
fn setup_dry_run_apply_token_copy_and_remove_second_prompt() {
    let scratch = ScratchDir::new("setup-flow");

    // 1. Dry run shows numbered plan in plain words and makes no changes.
    let dry = run_eva(&["setup", "--dry-run", "--no-autostart"], &scratch);
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_stdout = String::from_utf8_lossy(&dry.stdout);
    assert!(dry_stdout.contains("1. "), "expected numbered plan:\n{dry_stdout}");
    assert!(
        dry_stdout.contains("[will do]"),
        "expected [will do] marker:\n{dry_stdout}"
    );
    assert!(
        dry_stdout.contains("[left out]"),
        "expected [left out] marker for --no-autostart:\n{dry_stdout}"
    );
    assert!(
        dry_stdout.contains("[note]"),
        "expected [note] marker for informational local-model scan:\n{dry_stdout}"
    );
    assert!(!scratch.eva_home().join("eva.toml").exists());
    assert!(!scratch.eva_home().join("secrets.env").exists());

    // Dry run --json
    let dry_json = run_eva(&["setup", "--dry-run", "--no-autostart", "--json"], &scratch);
    assert!(dry_json.status.success());
    let dry_doc: Value = serde_json::from_slice(&dry_json.stdout).expect("valid dry-run JSON");
    assert_eq!(dry_doc["dry_run"], true);
    assert_eq!(dry_doc["applied"], false);
    assert_eq!(dry_doc["plan"]["steps"][4]["note"], true);
    assert_eq!(dry_doc["plan"]["steps"][4]["done"], false);

    // 2. Apply with --yes --no-autostart
    let applied = run_eva(&["setup", "--yes", "--no-autostart"], &scratch);
    assert!(
        applied.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&applied.stderr)
    );
    let applied_stdout = String::from_utf8_lossy(&applied.stdout);
    let cfg_path = scratch.eva_home().join("eva.toml");
    let tok_path = scratch.eva_home().join("secrets.env");
    assert!(cfg_path.is_file(), "eva.toml should be created");
    assert!(tok_path.is_file(), "secrets.env should be created");

    // The first `eva open` after setup signs the browser in by itself.
    assert!(eva_setup::first_open_is_due(&scratch.eva_home()));

    // Config uses [[lanes]], not old [models.tier...] sections.
    let cfg_text = fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg_text.contains("[[lanes]]"), "cfg:\n{cfg_text}");
    assert!(!cfg_text.contains("[models."), "cfg:\n{cfg_text}");

    // Token is never printed; location and next commands are shown.
    let tok_raw = fs::read_to_string(&tok_path).unwrap();
    let token_val = tok_raw
        .trim()
        .strip_prefix("EVA_API_BEARER_TOKEN=")
        .expect("EVA_API_BEARER_TOKEN= prefix");
    assert_eq!(token_val.len(), 64);
    assert!(
        !applied_stdout.contains(token_val),
        "sign-in token must never be printed"
    );
    assert!(
        applied_stdout.contains("secrets.env"),
        "expected token file path:\n{applied_stdout}"
    );
    assert!(
        applied_stdout.contains("[note]"),
        "expected [note] marker in applied output:\n{applied_stdout}"
    );
    assert!(
        !applied_stdout.contains("eva service start"),
        "closing list must not suggest `eva service start` under --no-autostart:\n{applied_stdout}"
    );
    let open = expected_cli(&scratch, "open");
    let doctor = expected_cli(&scratch, "doctor");
    assert!(
        applied_stdout.contains("EVA_HOME=")
            && applied_stdout.contains("eva-d")
            && applied_stdout.contains(&open)
            && applied_stdout.contains(&doctor)
            && applied_stdout.contains("To let Eva start with this computer later, run:"),
        "expected manual eva-d start command with EVA_HOME, eva open, eva doctor, and later-registration hint:\n{applied_stdout}"
    );
    let start_pos = if cfg!(windows) {
        applied_stdout.find("eva-d.exe'").unwrap()
    } else {
        applied_stdout.find("EVA_HOME=").unwrap()
    };
    let open_pos = applied_stdout.find(&open).unwrap();
    let packs = expected_cli(&scratch, "packs");
    assert!(applied_stdout.contains(&format!("Ready-made setups to choose from: {packs}")), "{applied_stdout}");
    if cfg!(windows) {
        let split = applied_stdout.find("second PowerShell window").unwrap();
        assert!(start_pos < split && split < open_pos, "{applied_stdout}");
        let setup = expected_cli(&scratch, "setup");
        assert!(
            applied_stdout.contains(&format!(
                "To let Eva start with this computer later, run: {setup}"
            )),
            "{applied_stdout}"
        );
        for args in ["setup token --copy"] {
            let cmd = expected_cli(&scratch, args);
            assert!(
                applied_stdout.contains(&format!("`{cmd}`")),
                "{applied_stdout}"
            );
        }
    }
    assert!(
        start_pos < open_pos,
        "expected manual start command before `eva open`:\n{applied_stdout}"
    );

    // Apply --json also reports "note" outcome for the informational step.
    let applied_json = run_eva(&["setup", "--yes", "--no-autostart", "--json"], &scratch);
    assert!(applied_json.status.success());
    let applied_doc: Value =
        serde_json::from_slice(&applied_json.stdout).expect("valid applied JSON");
    assert_eq!(applied_doc["report"]["results"][4]["outcome"], "note");
    let next_cmds = applied_doc["next_commands"]
        .as_array()
        .expect("next_commands array");
    assert!(
        next_cmds[0]
            .as_str()
            .unwrap_or("")
            .contains("eva-d"),
        "expected first next_command to run eva-d: {next_cmds:?}"
    );
    assert!(
        next_cmds
            .iter()
            .all(|v| v.as_str() != Some("eva service start")),
        "next_commands must not include eva service start: {next_cmds:?}"
    );

    assert_eq!(next_cmds[1], open);
    assert_eq!(next_cmds[2], doctor);

    // 3. `eva setup token --copy` with platform fake clipboard tool and with empty PATH.
    {
        let bin_dir = scratch.path.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let captured = scratch.path.join("clipboard.txt");
        let fake_clip = common::install_fake_clipboard(&bin_dir, &captured);
        let expected_tool = fake_clip.tool_name;

        let mut cmd = eva_cmd(&["setup", "token", "--copy"], &scratch);
        cmd.env("PATH", &bin_dir);
        let copied = run_eva_cmd(&mut cmd);
        assert!(
            copied.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&copied.stderr)
        );
        let copy_stdout = String::from_utf8_lossy(&copied.stdout);
        let copy_stderr = String::from_utf8_lossy(&copied.stderr);
        assert!(!copy_stdout.contains(token_val));
        assert!(!copy_stderr.contains(token_val));
        assert_eq!(fs::read_to_string(&fake_clip.capture_path).unwrap().trim(), token_val);

        let mut cmd_json = eva_cmd(&["setup", "token", "--copy", "--json"], &scratch);
        cmd_json.env("PATH", &bin_dir);
        let copied_json = run_eva_cmd(&mut cmd_json);
        assert!(copied_json.status.success());
        let copy_doc: Value =
            serde_json::from_slice(&copied_json.stdout).expect("valid token copy JSON");
        assert_eq!(copy_doc["copied"], true);
        assert_eq!(copy_doc["tool"], expected_tool);
        assert!(!String::from_utf8_lossy(&copied_json.stdout).contains(token_val));

        // Empty PATH -> plain error, never leaks token.
        let empty_bin = scratch.path.join("empty-bin");
        fs::create_dir_all(&empty_bin).unwrap();
        let mut no_tool_cmd = eva_cmd(&["setup", "token", "--copy"], &scratch);
        no_tool_cmd.env("PATH", &empty_bin);
        let no_tool = run_eva_cmd(&mut no_tool_cmd);
        assert!(!no_tool.status.success());
        let no_tool_err = String::from_utf8_lossy(&no_tool.stderr);
        assert!(
            no_tool_err.contains("No clipboard tool found"),
            "stderr:\n{no_tool_err}"
        );
        assert!(!no_tool_err.contains(token_val));
    }

    // 4. `eva setup remove --yes --delete-data` asks a second explicit question naming the folder.
    let mut decline_child = eva_cmd(&["setup", "remove", "--yes", "--delete-data"], &scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn remove declined");
    decline_child
        .stdin
        .take()
        .unwrap()
        .write_all(b"no\n")
        .unwrap();
    let decline_out = wait_child_with_timeout(decline_child, DEFAULT_CMD_TIMEOUT);
    assert!(decline_out.status.success());
    let decline_err = String::from_utf8_lossy(&decline_out.stderr);
    assert!(
        decline_err.contains(&scratch.eva_home().display().to_string()),
        "second prompt must name the data folder:\n{decline_err}"
    );
    assert!(
        scratch.eva_home().exists(),
        "data folder must survive declined second prompt"
    );

    let mut accept_child = eva_cmd(&["setup", "remove", "--yes", "--delete-data"], &scratch)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn remove accepted");
    accept_child
        .stdin
        .take()
        .unwrap()
        .write_all(b"yes\n")
        .unwrap();
    let accept_out = wait_child_with_timeout(accept_child, DEFAULT_CMD_TIMEOUT);
    assert!(
        accept_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&accept_out.stderr)
    );
    assert!(
        !scratch.eva_home().exists(),
        "data folder should be removed after explicit 'yes'"
    );
}

#[test]
fn open_print_unreachable_and_loopback_health_launch() {
    let scratch = ScratchDir::new("open-flow");

    // Pick a free loopback port and leave it closed first.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    let expected_url = format!("http://127.0.0.1:{port}/app/");

    // --print only prints the address.
    let printed = run_eva(&["open", "--print"], &scratch);
    assert!(printed.status.success());
    assert_eq!(String::from_utf8_lossy(&printed.stdout).trim(), expected_url);

    let printed_json = run_eva(&["open", "--print", "--json"], &scratch);
    assert!(printed_json.status.success());
    let doc: Value = serde_json::from_slice(&printed_json.stdout).expect("valid open --print JSON");
    assert_eq!(doc["url"], expected_url);
    assert_eq!(doc["opened"], false);

    // Unreachable daemon gives plain start instructions.
    let down = run_eva(&["open"], &scratch);
    assert!(!down.status.success());
    let down_err = String::from_utf8_lossy(&down.stderr);
    assert!(
        down_err.contains("eva-d") && down_err.contains(&expected_url),
        "expected start instructions:\n{down_err}"
    );

    // Reachable loopback health endpoint + platform fake opener on PATH.
    {
        let server = TcpListener::bind(format!("127.0.0.1:{port}")).expect("rebind loopback");
        let handle = thread::spawn(move || {
            if let Some(mut sock) = accept_with_timeout(&server, DEFAULT_ACCEPT_TIMEOUT) {
                let mut buf = [0u8; 256];
                let _ = sock.read(&mut buf);
                let _ = sock.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
                );
            }
        });

        let bin_dir = scratch.path.join("bin");
        fs::create_dir_all(&bin_dir).unwrap();
        let opened_file = scratch.path.join("opened-url.txt");
        write_fake_opener(&bin_dir, &opened_file);

        let mut open_cmd = eva_cmd(&["open", "--json"], &scratch);
        open_cmd.env("PATH", &bin_dir);
        let opened = run_eva_cmd(&mut open_cmd);
        handle.join().unwrap();
        assert!(
            opened.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&opened.stderr)
        );
        let open_doc: Value = serde_json::from_slice(&opened.stdout).expect("valid open JSON");
        assert_eq!(open_doc["url"], expected_url);
        assert_eq!(open_doc["reachable"], true);
        assert_eq!(open_doc["opened"], true);
        assert_eq!(fs::read_to_string(&opened_file).unwrap().trim(), expected_url);
    }
}

fn await_browser_args(mut capture: impl FnMut() -> std::io::Result<String>) -> String {
    let deadline = std::time::Instant::now() + DEFAULT_CMD_TIMEOUT;
    loop {
        match capture() {
            Ok(text) if text.ends_with('\n') => return text,
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => panic!("read captured browser arguments: {err}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "browser did not finish writing its arguments"
        );
        thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[test]
fn detached_browser_capture_waits_for_written_arguments() {
    // Reproduce the gap between creating and writing the capture on a busy runner.
    let mut reads = [
        Err(std::io::ErrorKind::NotFound.into()),
        Ok(String::new()),
        Ok("--app=".to_owned()),
        Ok("--app=http://localhost/app/\n".to_owned()),
    ]
    .into_iter();
    assert_eq!(
        await_browser_args(|| reads.next().expect("read past a complete capture")),
        "--app=http://localhost/app/\n"
    );
}

#[test]
fn open_app_launches_app_browser_or_falls_back_to_default() {
    let scratch = ScratchDir::new("open-app");
    let server = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = server.local_addr().unwrap().port();
    let expected_url = format!("http://127.0.0.1:{port}/app/");
    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();

    // Serve two health probes: one for app-mode browser present, one for fallback.
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let Some(mut sock) = accept_with_timeout(&server, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let mut buf = [0u8; 256];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
            );
        }
    });

    // 1. With fake chromium on PATH: passes single --app=<url> argument.
    let app_bin = scratch.path.join("app-bin");
    fs::create_dir_all(&app_bin).unwrap();
    let captured_app = scratch.path.join("app-args.txt");
    write_fake_app_browser(&app_bin, &captured_app);

    let mut app_cmd = eva_cmd(&["open", "--app", "--json"], &scratch);
    app_cmd.env("PATH", &app_bin);
    let app_out = run_eva_cmd(&mut app_cmd);
    assert!(
        app_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&app_out.stderr)
    );
    let app_doc: Value = serde_json::from_slice(&app_out.stdout).expect("valid open --app JSON");
    assert_eq!(app_doc["app_mode"], true);
    assert_eq!(app_doc["opened"], true);
    // A detached process can create its file before writing any bytes.
    // Wait for the complete capture and still check every argument.
    let args_text = await_browser_args(|| fs::read_to_string(&captured_app));
    assert_eq!(args_text.trim(), format!("--app={expected_url}"));

    // 2. Without any app-mode browser on PATH (only default opener): falls back and says so.
    let fallback_bin = scratch.path.join("fallback-bin");
    fs::create_dir_all(&fallback_bin).unwrap();
    let opened_file = scratch.path.join("fallback-url.txt");
    write_fake_opener(&fallback_bin, &opened_file);

    let mut fb_cmd = eva_cmd(&["open", "--app"], &scratch);
    fb_cmd.env("PATH", &fallback_bin);
    let fb_out = run_eva_cmd(&mut fb_cmd);
    handle.join().unwrap();
    assert!(
        fb_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&fb_out.stderr)
    );
    let fb_stdout = String::from_utf8_lossy(&fb_out.stdout);
    assert!(
        fb_stdout.contains("default browser"),
        "expected fallback notice, got:\n{fb_stdout}"
    );
    assert_eq!(fs::read_to_string(&opened_file).unwrap().trim(), expected_url);
}

#[test]
fn service_status_and_logs_report_health_and_tail_log_file() {
    let scratch = ScratchDir::new("service-status");
    let server = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = server.local_addr().unwrap().port();
    fs::write(
        scratch.eva_home().join("eva.toml"),
        format!("[server]\nbind = \"127.0.0.1:{port}\"\n"),
    )
    .unwrap();
    fs::write(
        scratch.eva_home().join("eva-d.log"),
        "first line\nsecond line\nthird line\n",
    )
    .unwrap();

    let body = r#"{"service":"eva-d","version":"0.9.6","started_at":"2026-12-04T02:00:00Z","status":"ok"}"#;
    let resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let handle = thread::spawn(move || {
        for _ in 0..2 {
            let Some(mut sock) = accept_with_timeout(&server, DEFAULT_ACCEPT_TIMEOUT) else {
                break;
            };
            let mut buf = [0u8; 256];
            let _ = sock.read(&mut buf);
            let _ = sock.write_all(resp.as_bytes());
        }
    });

    let plain = run_eva(&["service", "status"], &scratch);
    assert!(
        plain.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let plain_stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(plain_stdout.contains("answering"), "stdout:\n{plain_stdout}");
    assert!(plain_stdout.contains("0.9.6"), "stdout:\n{plain_stdout}");
    assert!(
        plain_stdout.contains("2026-12-04T02:00:00Z"),
        "stdout:\n{plain_stdout}"
    );
    assert!(
        plain_stdout.contains(&scratch.eva_home().display().to_string()),
        "stdout:\n{plain_stdout}"
    );

    let json_out = run_eva(&["service", "status", "--json"], &scratch);
    handle.join().unwrap();
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid status JSON");
    assert_eq!(doc["running"], true);
    assert_eq!(doc["version"], "0.9.6");
    assert_eq!(doc["started_at"], "2026-12-04T02:00:00Z");
    assert_eq!(doc["autostart"], false);

    // Logs from eva-d.log (last 2 lines)
    let logs = run_eva(&["service", "logs", "-n", "2"], &scratch);
    assert!(logs.status.success());
    assert_eq!(
        String::from_utf8_lossy(&logs.stdout),
        "second line\nthird line\n"
    );

    let logs_json = run_eva(&["service", "logs", "-n", "2", "--json"], &scratch);
    assert!(logs_json.status.success());
    let logs_doc: Value = serde_json::from_slice(&logs_json.stdout).expect("valid logs JSON");
    assert_eq!(logs_doc["lines"], serde_json::json!(["second line", "third line"]));
}

#[test]
fn machines_add_port_list_and_check_show_port_and_last_check() {
    let scratch = ScratchDir::new("machines-port");
    let bin_dir = scratch.path.join("bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let seen_args = scratch.path.join("ssh-args.txt");

    #[cfg(unix)]
    write_fake_executable(
        &bin_dir,
        "ssh",
        &format!(
            r#"printf '%s\n' "$@" >> "{}"
echo "debug1: kex: algorithm: mlkem768x25519-sha256" >&2
for arg in "$@"; do
  case "$arg" in
    *"echo %OS%"*)
      echo "posix"
      exit 0
      ;;
  esac
done
echo '{{"hostname":"demo-box","arch":"x86_64","cpu":"Demo CPU","ram_gib":32}}'
exit 0"#,
            seen_args.display()
        ),
        "",
    );
    #[cfg(windows)]
    {
        fs::write(
            bin_dir.join("ssh.logpath"),
            seen_args.to_string_lossy().as_bytes(),
        )
        .expect("write fake ssh logpath");
        common::write_rust_fake_exe(
            &bin_dir,
            "ssh",
            "fake-ssh-port-log",
            r##"
use std::io::Write;
fn main() {
    let exe = std::env::current_exe().unwrap();
    let log_path = std::fs::read_to_string(exe.with_extension("logpath")).unwrap();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(log_path.trim()).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    for a in &args {
        let _ = writeln!(f, "{a}");
    }
    eprintln!("debug1: kex: algorithm: mlkem768x25519-sha256");
    if args.iter().any(|a| a.contains("echo %OS%")) {
        println!("posix");
        return;
    }
    println!(r#"{{"hostname":"demo-box","arch":"x86_64","cpu":"Demo CPU","ram_gib":32}}"#);
}
"##,
        );
    }
    let fake_path = prepend_path(&bin_dir);

    // Add with --port 2222
    let added = run_eva(
        &["machines", "add", "demo-box", "user@192.0.2.10", "--port", "2222", "--json"],
        &scratch,
    );
    assert!(
        added.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    let add_doc: Value = serde_json::from_slice(&added.stdout).expect("valid add JSON");
    assert_eq!(add_doc["port"], 2222);

    // Check machine using fake ssh
    let mut check_cmd = eva_cmd(&["machines", "check", "demo-box"], &scratch);
    check_cmd.env("PATH", &fake_path);
    let checked = run_eva_cmd(&mut check_cmd);
    assert!(
        checked.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&checked.stderr)
    );
    let check_stdout = String::from_utf8_lossy(&checked.stdout);
    assert!(check_stdout.contains("2222"), "check output:\n{check_stdout}");
    assert!(
        check_stdout.contains("reachable") && check_stdout.contains("post-quantum"),
        "check output:\n{check_stdout}"
    );
    let ssh_args_text = fs::read_to_string(&seen_args).unwrap();
    assert!(
        ssh_args_text.contains("-p\n2222\n"),
        "expected -p 2222 in ssh args:\n{ssh_args_text}"
    );

    // List machine (plain + JSON) shows port and stored last_check
    let listed_plain = run_eva(&["machines"], &scratch);
    assert!(listed_plain.status.success());
    let list_stdout = String::from_utf8_lossy(&listed_plain.stdout);
    assert!(list_stdout.contains("2222"), "list output:\n{list_stdout}");
    assert!(
        list_stdout.contains("reachable") && list_stdout.contains("post-quantum"),
        "list output:\n{list_stdout}"
    );

    let listed_json = run_eva(&["machines", "--json"], &scratch);
    assert!(listed_json.status.success());
    let list_doc: Value = serde_json::from_slice(&listed_json.stdout).expect("valid list JSON");
    let row = &list_doc["machines"][0];
    assert_eq!(row["port"], 2222);
    assert_eq!(row["last_check"]["reachable"], true);
    assert_eq!(row["last_check"]["pq_kex"], true);
    assert!(row["last_check"]["checked_when"].as_str().is_some());
}

#[test]
fn plugins_list_shows_added_and_needs_key() {
    let scratch = ScratchDir::new("plugins-summary");

    let plain = run_eva(&["plugins"], &scratch);
    assert!(plain.status.success());
    let stdout = String::from_utf8_lossy(&plain.stdout);
    assert!(
        stdout.contains("No plugin accounts added yet"),
        "stdout:\n{stdout}"
    );

    let json_out = run_eva(&["plugins", "--json"], &scratch);
    assert!(json_out.status.success());
    let doc: Value = serde_json::from_slice(&json_out.stdout).expect("valid plugins JSON");
    assert_eq!(doc["accounts"].as_array().unwrap().len(), 0);
    let gh = doc["services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "github")
        .expect("github plugin");
    assert_eq!(gh["added"], false);
    assert_eq!(gh["needs_key"], true);
}

#[test]
fn settings_set_and_unset_validate_and_keep_comments() {
    let scratch = ScratchDir::new("settings-edit");
    let settings_path = scratch.eva_home().join("settings.toml");
    fs::write(
        &settings_path,
        "# Keep this comment\n[model]\nprovider = \"local\"\n",
    )
    .unwrap();

    let set_ok = run_eva(&["settings", "set", "model.provider", "vertex", "--json"], &scratch);
    assert!(
        set_ok.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&set_ok.stderr)
    );
    let set_doc: Value = serde_json::from_slice(&set_ok.stdout).expect("valid set JSON");
    assert_eq!(set_doc["name"], "model.provider");
    assert_eq!(set_doc["value"], "vertex");

    let set_tokens = run_eva(
        &["settings", "set", "vertex.thinking_room_tokens", "10000"],
        &scratch,
    );
    assert!(set_tokens.status.success());

    let raw = fs::read_to_string(&settings_path).unwrap();
    assert!(raw.contains("# Keep this comment"), "comment lost:\n{raw}");

    let bad = run_eva(&["settings", "set", "model.provider", "invalid"], &scratch);
    assert!(!bad.status.success());
    let bad_err = String::from_utf8_lossy(&bad.stderr);
    assert!(bad_err.contains("local") && bad_err.contains("vertex"), "stderr:\n{bad_err}");

    let unset_ok = run_eva(
        &["settings", "unset", "vertex.thinking_room_tokens", "--json"],
        &scratch,
    );
    assert!(unset_ok.status.success());
    let unset_doc: Value = serde_json::from_slice(&unset_ok.stdout).expect("valid unset JSON");
    assert_eq!(unset_doc["removed"], true);

    let show = run_eva(&["settings", "show", "--json"], &scratch);
    assert!(show.status.success());
    let show_doc: Value = serde_json::from_slice(&show.stdout).expect("valid show JSON");
    assert_eq!(show_doc["model"]["provider"]["value"], "vertex");
    assert_eq!(show_doc["vertex"]["thinking_room_tokens"]["source"], "default");
}

#[cfg(unix)]
#[test]
fn updated_commands_stay_quiet_on_broken_pipe() {
    let scratch = ScratchDir::new("broken-pipe");
    let cases: &[&[&str]] = &[
        &["setup", "--dry-run", "--no-autostart"],
        &["service", "status"],
        &["service", "logs"],
        &["open", "--print"],
        &["settings", "show"],
        &["machines"],
        &["plugins"],
    ];
    for args in cases {
        let mut child = eva_cmd(args, &scratch)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn eva");
        drop(child.stdout.take());
        let out = wait_child_with_timeout(child, DEFAULT_CMD_TIMEOUT);
        assert!(
            out.status.success(),
            "expected clean exit on broken pipe for {:?}, got {:?}, stderr: {}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.stderr.is_empty(),
            "expected empty stderr on broken pipe for {:?}, got: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn update_json_reports_version_platform_mode_and_rejects_http_source() {
    let scratch = ScratchDir::new("update-cli");
    let out = run_eva(&["update", "--json"], &scratch);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).expect("valid update JSON");
    assert_eq!(doc["current_version"], env!("CARGO_PKG_VERSION"));
    assert!(doc["platform"].as_str().unwrap_or("").contains('-'));
    assert!(matches!(
        doc["install_mode"].as_str(),
        Some("bundle" | "cargo" | "source")
    ));
    assert_eq!(doc["checked"], false);
    assert!(doc["rollback_note"]
        .as_str()
        .unwrap_or("")
        .contains("*.previous"));

    let bad = run_eva(
        &[
            "update",
            "--check",
            "--source",
            "http://example.com/releases/latest",
            "--json",
        ],
        &scratch,
    );
    assert!(!bad.status.success(), "http:// --source must be rejected");
}

#[test]
fn shortcut_dry_run_create_and_remove_in_scratch_home() {
    let scratch = ScratchDir::new("shortcut-cli");

    // 1. Dry-run previews without creating anything.
    let dry = run_eva(&["shortcut", "--dry-run", "--json"], &scratch);
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_doc: Value = serde_json::from_slice(&dry.stdout).expect("valid shortcut dry-run JSON");
    assert_eq!(dry_doc["action"], "create");
    assert_eq!(dry_doc["dry_run"], true);
    let shortcut_path = PathBuf::from(dry_doc["shortcut_path"].as_str().expect("shortcut_path"));
    assert!(
        shortcut_path.starts_with(&scratch.path),
        "shortcut path must stay inside scratch dir: {}",
        shortcut_path.display()
    );
    assert!(!shortcut_path.exists(), "dry-run must not write shortcut");

    // 2. Remove --dry-run on non-existent shortcut reports changed = false.
    let rm_dry = run_eva(&["shortcut", "--remove", "--dry-run", "--json"], &scratch);
    assert!(rm_dry.status.success());
    let rm_dry_doc: Value = serde_json::from_slice(&rm_dry.stdout).expect("valid remove dry-run JSON");
    assert_eq!(rm_dry_doc["action"], "remove");
    assert_eq!(rm_dry_doc["changed"], false);

    // 3. Create & remove on Unix (Windows .lnk creation invokes PowerShell, tested via mock host in unit tests).
    #[cfg(unix)]
    {
        let created = run_eva(&["shortcut", "--json"], &scratch);
        assert!(
            created.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&created.stderr)
        );
        assert!(shortcut_path.is_file(), "shortcut file must exist after create");

        let removed = run_eva(&["shortcut", "--remove", "--json"], &scratch);
        assert!(
            removed.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&removed.stderr)
        );
        let rm_doc: Value = serde_json::from_slice(&removed.stdout).expect("valid remove JSON");
        assert_eq!(rm_doc["changed"], true);
        assert!(!shortcut_path.exists(), "shortcut file must be removed");
    }
}

/// A port nothing listens on right now.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind a free port")
        .local_addr()
        .expect("local address")
        .port()
}

#[test]
fn setup_server_plans_binds_and_names_the_next_step_without_a_start_up_unit() {
    let scratch = ScratchDir::new("setup-server");
    let cfg_path = scratch.eva_home().join("eva.toml");
    let port = free_port();
    let port_arg = port.to_string();
    let bind = format!("0.0.0.0:{port}");

    // 1. Without --server nothing about a server is said, in words or in JSON; --port needs it.
    let plain = run_eva(&["setup", "--dry-run", "--no-autostart"], &scratch);
    assert!(plain.status.success());
    assert!(!String::from_utf8_lossy(&plain.stdout).contains("Server:"));
    let plain_json = run_eva(
        &["setup", "--dry-run", "--no-autostart", "--json"],
        &scratch,
    );
    let plain_doc: Value = serde_json::from_slice(&plain_json.stdout).expect("valid JSON");
    assert!(plain_doc.get("server").is_none(), "{plain_doc}");
    let lone_port = run_eva(&["setup", "--dry-run", "--port", &port_arg], &scratch);
    assert_eq!(
        lone_port.status.code(),
        Some(2),
        "--port without --server is a usage error"
    );
    let on_remove = run_eva(&["setup", "--server", "remove", "--dry-run"], &scratch);
    assert_eq!(on_remove.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&on_remove.stderr)
        .contains("--server belongs to `eva setup` itself"));

    // 2. The dry run says what --server adds, and changes nothing.
    let server_args = ["setup", "--server", "--port", &port_arg, "--no-autostart"];
    let dry = run_eva(&[&server_args[..], &["--dry-run"]].concat(), &scratch);
    assert!(
        dry.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let dry_stdout = String::from_utf8_lossy(&dry.stdout);
    let level_pos = dry_stdout.find("Safety level:").expect("safety level line");
    let server_pos = dry_stdout
        .find(&format!(
            "Server: Eva will listen on every network address of this computer ({bind})"
        ))
        .unwrap_or_else(|| panic!("expected the Server line:\n{dry_stdout}"));
    assert!(
        level_pos < server_pos,
        "Server line follows the safety level:\n{dry_stdout}"
    );
    assert!(
        dry_stdout.contains("still needs the sign-in token or a one-time link")
            && dry_stdout.contains("Plain http:// on a home network is not encrypted.")
            && dry_stdout.contains("`eva connect` then prints a one-time link"),
        "expected who can get in and what comes next:\n{dry_stdout}"
    );
    assert!(!scratch.eva_home().join("eva.toml").exists());
    assert!(!scratch.eva_home().join("secrets.env").exists());

    let dry_json = run_eva(
        &[&server_args[..], &["--dry-run", "--json"]].concat(),
        &scratch,
    );
    assert!(dry_json.status.success());
    let dry_doc: Value = serde_json::from_slice(&dry_json.stdout).expect("valid dry-run JSON");
    assert_eq!(dry_doc["server"]["bind"], bind.as_str());
    assert_eq!(dry_doc["server"]["port"], port);
    assert_eq!(dry_doc["server"]["applied"], false);
    assert_eq!(dry_doc["server"]["restarted"], false);
    let next = dry_doc["server"]["next_commands"]
        .as_array()
        .expect("next_commands");
    assert_eq!(next.len(), 2, "{next:?}");
    assert!(next[0].as_str().unwrap().contains("eva-d"), "{next:?}");
    let connect = expected_cli(&scratch, "connect");
    assert_eq!(next[1], connect);
    assert!(
        !cfg_path.exists(),
        "a dry run with --json writes nothing either"
    );

    // 3. A port another program listens on is refused before anything is written.
    let taken = TcpListener::bind("127.0.0.1:0").expect("hold a port");
    let taken_port = taken.local_addr().unwrap().port().to_string();
    let refused = run_eva(
        &[
            "setup",
            "--server",
            "--port",
            &taken_port,
            "--yes",
            "--no-autostart",
        ],
        &scratch,
    );
    assert_eq!(refused.status.code(), Some(1));
    let refused_err = String::from_utf8_lossy(&refused.stderr);
    assert!(
        refused_err.contains(&format!(
            "Port {taken_port} is used by another program on this computer"
        )) && refused_err.contains("Nothing was changed."),
        "stderr: {refused_err}"
    );
    assert!(!cfg_path.exists(), "a refused port must not start setup");
    drop(taken);

    // 4. Applied without a start-up unit: the address is written, nothing is restarted, and
    //    the run ends with the command that starts Eva and `eva connect`. No token is printed.
    let applied = run_eva(&[&server_args[..], &["--yes"]].concat(), &scratch);
    assert!(
        applied.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&applied.stderr)
    );
    let applied_stdout = String::from_utf8_lossy(&applied.stdout);
    let cfg_text = fs::read_to_string(&cfg_path).unwrap();
    assert!(
        cfg_text.contains(&format!("bind = \"{bind}\"")),
        "cfg:\n{cfg_text}"
    );
    assert!(
        cfg_text.contains("[[lanes]]"),
        "the rest of eva.toml is kept:\n{cfg_text}"
    );
    let tail = applied_stdout
        .rsplit_once("Server: Eva's listening address in ")
        .unwrap_or_else(|| panic!("expected the closing Server block:\n{applied_stdout}"))
        .1;
    assert!(
        tail.contains(&format!("is now {bind} (it was 127.0.0.1:")),
        "{tail}"
    );
    assert!(
        tail.contains("so Eva was not restarted. Start it by hand"),
        "{tail}"
    );
    assert!(tail.trim_end().ends_with(&connect), "{tail}");
    if cfg!(windows) {
        assert!(tail.contains("second PowerShell window"), "{tail}");
    }
    assert!(
        !tail.contains("#pair="),
        "no link without a running Eva:\n{tail}"
    );
    let token = fs::read_to_string(scratch.eva_home().join("secrets.env")).unwrap();
    let token = token
        .trim()
        .strip_prefix("EVA_API_BEARER_TOKEN=")
        .expect("token line");
    assert!(
        !applied_stdout.contains(token),
        "the sign-in token is never printed"
    );

    // 5. Again on the install that now exists, with --json: one document, no token, and the
    //    address already there.
    let again = run_eva(&[&server_args[..], &["--yes", "--json"]].concat(), &scratch);
    assert!(again.status.success());
    let again_text = String::from_utf8_lossy(&again.stdout);
    let again_doc: Value = serde_json::from_str(&again_text).expect("one JSON document");
    assert_eq!(again_doc["ok"], true);
    assert_eq!(again_doc["server"]["bind"], bind.as_str());
    assert_eq!(again_doc["server"]["applied"], true);
    assert_eq!(again_doc["server"]["restarted"], false);
    assert_eq!(again_doc["server"]["next_commands"][1], connect);
    assert!(again_doc["server"].get("problem").is_none());
    assert!(!again_text.contains(token), "never the token");
    assert_eq!(
        fs::read_to_string(&cfg_path).unwrap(),
        cfg_text,
        "nothing more changes"
    );
}

#[test]
fn try_requires_a_person_for_clipboard_access_and_rejects_json_before_setup() {
    let scratch = ScratchDir::new("try-guard");
    let help = run_eva(&["try", "--help"], &scratch);
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(help.status.success() && text.contains("--no-open"));
    assert!(text.contains("--copy-token") && text.contains("Clipboard history"));
    for from_worker in [false, true] {
        let mut cmd = eva_cmd(&["try", "--copy-token", "--no-open"], &scratch);
        if from_worker {
            cmd.env("EVA_STARTED_BY_EVA", "1");
        }
        let refused = run_eva_cmd(&mut cmd);
        assert_eq!(refused.status.code(), Some(2));
        assert!(refused.stdout.is_empty());
        assert!(String::from_utf8_lossy(&refused.stderr).contains("person at this computer"));
    }
    let refused = run_eva(&["try", "--json"], &scratch);
    let report: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(refused.status.code(), Some(2));
    assert!(report["error"].as_str().unwrap().contains("foreground"));
    assert!(scratch.eva_home().read_dir().unwrap().next().is_none());
}

#[test]
fn a_program_that_eva_started_cannot_answer_for_a_folder() {
    let scratch = ScratchDir::new("trust-guard");
    let folder = scratch.path.join("demo-repo");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join(".mcp.json"), r#"{"mcpServers":{"db":{"command":"node"}}}"#).unwrap();
    let store = scratch.eva_home().join("trusted-folders.json");
    for answer in ["yes", "no", "forget"] {
        let refused = run_eva_cmd(eva_cmd(&["trust", answer, folder.to_str().unwrap()], &scratch).env("EVA_STARTED_BY_EVA", "1"));
        assert!(!refused.status.success() && !store.exists(), "{answer}: {}", String::from_utf8_lossy(&refused.stderr));
    }
    let shown = run_eva_cmd(eva_cmd(&["trust", "show", folder.to_str().unwrap()], &scratch).env("EVA_STARTED_BY_EVA", "1"));
    assert!(shown.status.success() && String::from_utf8_lossy(&shown.stdout).contains("node"), "{shown:?}");
    assert!(run_eva(&["trust", "yes", folder.to_str().unwrap()], &scratch).status.success() && store.exists(), "a person can");
}

#[test]
fn try_uses_only_sibling_programs_isolates_setup_and_keeps_data_when_startup_fails() {
    let scratch = ScratchDir::new("try-sibling");
    let bin = scratch.path.join("unpacked bin");
    let temp = scratch.path.join("temp");
    let installed = scratch.path.join("installed");
    for folder in [&bin, &temp, &installed] {
        fs::create_dir(folder).unwrap();
    }
    let cli = bin.join(format!("eva{}", std::env::consts::EXE_SUFFIX));
    fs::copy(eva_bin(), &cli).unwrap();
    let old_config = scratch.eva_home().join("eva.toml");
    fs::write(&old_config, "keep this install").unwrap();
    let run = || {
        let mut cmd = Command::new(&cli);
        cmd.args(["try", "--no-open"])
            .env("HOME", scratch.home())
            .env("USERPROFILE", scratch.home())
            .env("EVA_HOME", scratch.eva_home())
            .env("TEMP", &temp)
            .env("TMP", &temp)
            .env("TMPDIR", &temp)
            .env("PATH", &installed)
            .env("EVA_NO_FIXED_PATHS", "1")
            .env("EVA_API_BEARER_TOKEN", "synthetic-override");
        run_eva_cmd(&mut cmd)
    };
    let name = format!("eva-d{}", std::env::consts::EXE_SUFFIX);
    fs::write(installed.join(&name), b"wrong copy").unwrap();
    let absent = run();
    assert!(!absent.status.success());
    assert!(String::from_utf8_lossy(&absent.stderr).contains("same folder"));
    assert!(temp.read_dir().unwrap().next().is_none());
    // An unrelated executable cannot claim readiness or inherit auth settings.
    #[cfg(unix)]
    write_executable(
        &bin.join(&name),
        r#"#!/bin/sh
[ "$1" = "--home" ] && [ "$2" = "$EVA_HOME" ] || exit 1
[ "$HOME" = "$USERPROFILE" ] && [ "$EVA_STARTED_BY_EVA" = "1" ] || exit 1
[ "$EVA_TRIAL" = "1" ] || exit 1
[ "${#EVA_TRIAL_FILE_ID}" = "32" ] || exit 1
[ -z "$EVA_API_BEARER_TOKEN" ] || exit 1
printf '%s' "$EVA_TRIAL_FILE_ID" > "$HOME/checked"
printf 'untrusted child output\n'
printf 'untrusted child error\n' >&2
"#,
    );
    #[cfg(windows)]
    common::write_rust_fake_exe(
        &bin,
        "eva-d",
        "trial-exit",
        r#"
fn main() {
    use std::{env,fs,path::Path};
    assert_eq!(env::args().nth(1).unwrap(), "--home");
    assert_eq!(env::args().nth(2).unwrap(), env::var("EVA_HOME").unwrap());
    assert_eq!(env::var("HOME").unwrap(), env::var("USERPROFILE").unwrap());
    assert_eq!(env::var("EVA_STARTED_BY_EVA").unwrap(), "1");
    assert_eq!(env::var("EVA_TRIAL").unwrap(), "1");
    assert!(env::var_os("EVA_API_BEARER_TOKEN").is_none());
    fs::write(Path::new(&env::var("HOME").unwrap()).join("checked"), env::var("EVA_TRIAL_FILE_ID").unwrap()).unwrap();
    println!("untrusted child output");
    eprintln!("untrusted child error");
}
"#,
    );
    let failed = run();
    let stdout = String::from_utf8(failed.stdout).unwrap();
    let stderr = String::from_utf8(failed.stderr).unwrap();
    assert!(!failed.status.success());
    assert!(stderr.contains("sign-in enabled"), "{stderr}");
    assert!(!stdout.contains("is ready"));
    assert!(!stdout.contains("untrusted") && !stderr.contains("untrusted"));
    let trial = temp.read_dir().unwrap().next().unwrap().unwrap().path();
    assert!(trial
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("eva-try-"));
    assert!(trial.join("home/checked").is_file());
    let practice = trial.join("home").join("work");
    assert!(practice.is_dir());
    assert!(stdout.contains(&format!("Work folder in {}", practice.display())));
    assert!(stdout.contains("without your saved projects, accounts or plugin settings"));
    let data = trial.join("data");
    let config: toml::Value = fs::read_to_string(data.join("eva.toml"))
        .unwrap()
        .parse()
        .unwrap();
    let bind: std::net::SocketAddr = config["server"]["bind"].as_str().unwrap().parse().unwrap();
    assert_eq!(bind.ip(), std::net::Ipv4Addr::LOCALHOST);
    assert_ne!(bind.port(), 0);
    assert_eq!(config["lanes"][0]["enabled"].as_bool(), Some(false));
    let wb = Path::new(config["workbench"]["wb_bin"].as_str().unwrap());
    assert_eq!(wb.parent(), Some(bin.as_path()));
    let level: Value =
        serde_json::from_slice(&fs::read(data.join("work-level.json")).unwrap()).unwrap();
    assert_eq!(level["level"], "safe");
    let generated = fs::read_to_string(data.join("secrets.env")).unwrap();
    let file_id = fs::read_to_string(trial.join("home/checked")).unwrap();
    assert_eq!(file_id.len(), 32);
    assert!(file_id
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')));
    let mut lines = generated.lines();
    let token = lines
        .next()
        .unwrap()
        .strip_prefix("EVA_API_BEARER_TOKEN=")
        .unwrap();
    assert!(token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()));
    assert!(lines.next() == Some(format!("# Eva trial {file_id}").as_str()));
    assert!(lines.next().is_none());
    assert!(!token.contains(&file_id) && !stdout.contains(&file_id) && !stderr.contains(&file_id));
    assert!(!stdout.contains(token) && !stderr.contains(token));
    assert_eq!(
        fs::read_to_string(&old_config).unwrap(),
        "keep this install"
    );
    assert_eq!(scratch.eva_home().read_dir().unwrap().count(), 1);
    assert!(scratch.home().read_dir().unwrap().next().is_none());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(trial).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(data.join("secrets.env"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
}

#[test]
fn top_level_help_and_help_all_cover_bare_eva_options_and_subcommands() {
    let scratch = ScratchDir::new("help-bare-eva");
    let help_flag = run_eva(&["--help"], &scratch);
    let help_cmd = run_eva(&["help"], &scratch);
    let help_all = run_eva(&["help", "all"], &scratch);
    assert!(help_flag.status.success() && help_cmd.status.success() && help_all.status.success());

    let flag_out = String::from_utf8_lossy(&help_flag.stdout);
    let cmd_out = String::from_utf8_lossy(&help_cmd.stdout);
    let all_out = String::from_utf8_lossy(&help_all.stdout);

    for (label, text) in [("--help", &flag_out), ("help", &cmd_out), ("help all", &all_out)] {
        assert!(
            text.contains("Usage: eva [OPTIONS] [COMMAND | TASK]"),
            "{label} should show optional command/task usage:\n{text}"
        );
        assert!(
            !text.contains("Usage: eva [OPTIONS] <COMMAND>"),
            "{label} must not claim a command is required:\n{text}"
        );
        for opt in ["-c", "-r", "-m", "-p", "--yolo", "--add-dir"] {
            assert!(text.contains(opt), "{label} missing bare eva option {opt}:\n{text}");
        }
    }

    assert_ne!(cmd_out.as_ref(), all_out.as_ref(), "`eva help all` should list more than `eva help`");
    for opt in [
        "--continue",
        "--resume",
        "--model",
        "--print",
        "--dangerously-skip-permissions",
        "--bypass",
        "--effort",
        "--thinking",
        "--system-prompt",
        "--append-system-prompt",
        "--max-turns",
        "--max-steps",
        "--no-web",
        "--no-plugins",
        "--show-thinking",
        "--file",
        "--output-format",
        "--check",
        "--allow",
    ] {
        assert!(all_out.contains(opt), "`eva help all` missing bare eva option {opt}:\n{all_out}");
    }
    for nested in ["    show ", "    set ", "    unset ", "    add ", "    serve ", "    planner "] {
        assert!(all_out.contains(nested), "`eva help all` missing nested subcommand {nested:?}:\n{all_out}");
    }

    let wrong = run_eva(&["-p", "--lane", "demo", "hi"], &scratch);
    assert_eq!(wrong.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&wrong.stderr);
    assert!(
        stderr.contains("eva help all") && !stderr.contains("eva chat --help"),
        "wrong bare eva option should point to eva help all, got:\n{stderr}"
    );
}
