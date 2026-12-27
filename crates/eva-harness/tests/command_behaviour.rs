//! How long a command and what it starts may live, and what is left out of its output before it
//! is cut.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use eva_harness::tools::RunCommandTool;
use eva_harness::{Tool, ToolContext, ToolOutput, Workspace};
use serde_json::{json, Value};

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!("eva-command-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&path).unwrap();
        Self(std::fs::canonicalize(path).unwrap())
    }

    fn sh(&self, line: &str, set: impl FnOnce(&mut ToolContext)) -> ToolOutput {
        self.call(sh(line), set)
    }

    fn call(&self, args: Value, set: impl FnOnce(&mut ToolContext)) -> ToolOutput {
        let workspace = Workspace::new(&self.0).unwrap();
        let cancel = AtomicBool::new(false);
        let mut ctx = ToolContext::new(&workspace, &cancel);
        set(&mut ctx);
        RunCommandTool.run(args, &ctx)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap_or_default()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A program that a test left running, by its process id. It ends with the test.
struct Started(String);

impl Drop for Started {
    fn drop(&mut self) {
        let _ = Command::new("kill").arg(self.0.trim()).status();
    }
}

fn sh(line: &str) -> Value {
    json!({"program": "sh", "args": ["-c", line]})
}

fn is_alive(pid: &str) -> bool {
    Command::new("kill").args(["-0", pid.trim()]).status().unwrap().success()
}

/// Whether the file grows within a few seconds: whoever writes to it is alive and well.
fn grows(file: &Path) -> bool {
    let size = || std::fs::metadata(file).map_or(0, |m| m.len());
    let (before, start) = (size(), Instant::now());
    while start.elapsed() < Duration::from_secs(5) {
        if size() > before {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// Run `line` in several shells until its time is up, with `server` as what it leaves running, and
/// look at what is left.
fn after_the_time_is_up(server: &str, line: &str, look: impl Fn(&str, &Folder, &ToolOutput) + Sync) {
    let line = line.replace("SERVER", &format!("{server} > server.log 2>&1 & echo $! > server.pid; sleep 0.3; echo > reached"));
    let has = |shell: &&str| Command::new(shell).args(["-c", "true"]).status().is_ok();
    std::thread::scope(|scope| {
        for shell in ["sh", "dash", "bash"].into_iter().filter(has) {
            let (line, look) = (&line, &look);
            scope.spawn(move || {
                let (dir, out) = run_until_the_time_is_up(shell, line);
                let server = Started(dir.read("server.pid"));
                assert!(is_alive(&server.0), "{shell}: '{line}' stopped the server too");
                look(shell, &dir, &out);
            });
        }
    });
}

/// On a busy computer the time can be up before the shell is past its server. That run shows
/// nothing, so the next one gets more time.
fn run_until_the_time_is_up(shell: &str, line: &str) -> (Folder, ToolOutput) {
    for secs in [2, 5, 15] {
        let dir = Folder::new();
        let (start, clock) = (Instant::now(), SystemTime::now());
        let out = dir.call(json!({"program": shell, "args": ["-c", line], "timeout_secs": secs}), |_| {});
        // Less than the 40 seconds that the line would take by itself.
        assert!(start.elapsed() < Duration::from_secs(secs + 20), "{:?}", start.elapsed());
        assert!(out.content.starts_with(&format!("Command timed out after {secs}s and was stopped.")), "{}", out.content);
        let reached = std::fs::metadata(dir.0.join("reached")).and_then(|m| m.modified());
        let after = reached.ok().and_then(|at| at.duration_since(clock).ok());
        if after.is_some_and(|after| after + Duration::from_secs(1) < Duration::from_secs(secs)) {
            return (dir, out);
        }
        drop(Started(dir.read("server.pid")));
    }
    panic!("{shell}: '{line}' did not get past its server in 15 seconds");
}

/// The `&` in what a script is given is no job of the line.
#[test]
fn time_that_runs_out_stops_all_of_a_script_whatever_it_is_given() {
    let dir = Folder::new();
    std::fs::write(dir.0.join("run.sh"), "sh -c 'echo $$ > first.pid; sleep 40; true' | cat\n").unwrap();
    dir.call(json!({"program": "sh", "args": ["run.sh", "a & b"], "timeout_secs": 3}), |_| {});
    let first = Started(dir.read("first.pid"));
    assert!(!is_alive(&first.0), "the first program of the script goes on");
}

#[test]
fn time_that_runs_out_stops_the_command_and_not_what_it_started_in_the_background() {
    let client = "sh -c 'echo $$ > client.pid; sleep 40; true'";
    // The last program on a line often takes the place of the shell. Then it has the server among
    // its own programs.
    for line in [format!("SERVER; {client}"), format!("SERVER; {client}; touch after"), format!("SERVER; {client} | cat | cat")] {
        after_the_time_is_up("sleep 60", &line, |shell, dir, out| {
            assert!(out.content.contains("[eva: a program this command started is still running"), "{}", out.content);
            assert!(!is_alive(&dir.read("client.pid")), "{shell}: '{line}' goes on");
            // What the answer says to call stops the rest.
            let from = out.content.find("{\"program\"").expect("a call to copy");
            let to = from + out.content[from..].find('}').unwrap() + 1;
            dir.call(serde_json::from_str(&out.content[from..to]).unwrap(), |_| {});
            std::thread::sleep(Duration::from_millis(200));
            assert!(!is_alive(&dir.read("server.pid")), "{shell}: {}", out.content);
            assert!(!dir.0.join("after").exists(), "{shell}: '{line}' went on");
        });
    }
}

/// Node and others listen to Ctrl-C again, although the shell that started them said not to.
#[test]
fn a_server_that_listens_to_ctrl_c_goes_on_too() {
    let server = "perl -e '$SIG{INT} = \"DEFAULT\"; sleep 60'";
    if Command::new("perl").args(["-e", "1"]).status().is_err() {
        return;
    }
    for line in ["SERVER; sleep 40", "SERVER; sleep 40; true", "SERVER; sh -c 'sleep 40; true'", "SERVER; sleep 40 | cat; true"] {
        after_the_time_is_up(server, line, |_, _, _| {});
    }
}

#[test]
fn what_a_line_waits_for_goes_on_and_a_client_that_catches_ctrl_c_does_not() {
    after_the_time_is_up("sleep 60", "SERVER; wait", |_, _, _| {});
    let client = "sh -c 'trap \"exit 0\" INT; echo $$ > client.pid; while :; do sleep 0.1; done'";
    let line = format!("SERVER; {client} && touch after");
    after_the_time_is_up("sleep 60", &line, |shell, dir, _| {
        std::thread::sleep(Duration::from_millis(300));
        assert!(!is_alive(&dir.read("client.pid")) && !dir.0.join("after").exists(), "{shell} went on with the line");
    });
    let client = "sh -c 'trap \"\" INT; echo $$ > client.pid; while :; do sleep 0.1; done'";
    after_the_time_is_up("sleep 60", &format!("SERVER; {client}; true"), |shell, dir, _| {
        assert!(!is_alive(&dir.read("client.pid")), "{shell}: a client that does not listen goes on");
    });
}

#[test]
fn a_command_that_does_not_listen_is_stopped_for_good() {
    let dir = Folder::new();
    let start = Instant::now();
    let line = "trap '' INT; echo $$ > stubborn.pid; echo 'a & b'; while :; do sleep 0.2; done";
    let out = dir.sh(line, |ctx| ctx.command_timeout = Duration::from_secs(1));
    assert!(start.elapsed() < Duration::from_secs(6), "{:?}", start.elapsed());
    assert!(out.is_error && out.content.contains("timed out"), "{}", out.content);
    assert!(!is_alive(&dir.read("stubborn.pid")));
    assert!(!out.content.contains("still running"), "{}", out.content);
    // An & in a text starts nothing, so nothing is said to be left.
    let out = dir.sh("echo 'a & b'; sleep 20", |ctx| ctx.command_timeout = Duration::from_secs(1));
    assert!(out.content.contains("a & b") && !out.content.contains("still running"), "{}", out.content);
}

/// A server writes a line for every request. When nobody reads its output any more, the next line
/// would end it.
#[test]
fn a_program_left_running_goes_on_when_eva_has_ended() {
    let Some(folder) = std::env::var_os("EVA_TEST_LEAVES_A_SERVER") else {
        let dir = Folder::new();
        let run = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "a_program_left_running_goes_on_when_eva_has_ended"])
            .env("EVA_TEST_LEAVES_A_SERVER", &dir.0)
            .output()
            .unwrap();
        assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stdout));
        std::thread::sleep(Duration::from_millis(500));
        let _server = Started(dir.read("server.pid"));
        assert!(grows(&dir.0.join("requests")), "the server ended with Eva");
        return;
    };
    let dir = std::mem::ManuallyDrop::new(Folder(folder.into()));
    let server = "while :; do echo out; echo err >&2; echo served >> requests; sleep 0.1; done";
    let out = dir.sh(&format!("({server}) & echo $! > server.pid"), |_| {});
    assert!(out.content.contains("is still running"), "{}", out.content);
}

#[test]
fn a_progress_bar_shows_its_last_state() {
    let dir = Folder::new();
    let bar = "i=0; while [ $i -lt 300 ]; do i=$((i+1)); printf 'loading %d of 300\\r' $i; done;";
    let out = dir.sh(&format!("echo begin; {bar} echo; echo done"), |_| {});
    assert_eq!(
        out.content,
        "exit status: 0\nbegin\nloading 300 of 300\n[eva: 299 earlier states of the line above left out]\ndone\n"
    );
    // Also when the bar never ended its line, and when a bar is wiped with spaces.
    let out = dir.sh(&format!("{bar} printf '                 \\r'; sleep 9"), |ctx| ctx.command_timeout = Duration::from_secs(1));
    assert!(out.content.contains("stopped.") && out.content.contains("\nloading 300 of 300\n[eva: 299 earlier"), "{}", out.content);
    // A line end of Windows and a short rewrite are no progress bar.
    let out = dir.sh("printf 'one\\r\\ntwo\\r\\nold\\rnew\\n'", |_| {});
    assert_eq!(out.content, "exit status: 0\none\r\ntwo\r\nold\rnew\n");
}

#[test]
fn a_line_that_comes_again_and_again_is_shown_once_and_counted() {
    let dir = Folder::new();
    let many = |text: &str, times: usize| format!("i=0; while [ $i -lt {times} ]; do i=$((i+1)); echo '{text}'; done;");
    let line = format!("echo first; {} echo 'the reason'; {} exit 4", many("waiting for the port", 5000), many("0", 5));
    let out = dir.sh(&line, |ctx| ctx.output_limit = 2000);
    assert_eq!(
        out.content,
        "exit status: 4\nfirst\nwaiting for the port\n[eva: the line above came 4999 more times]\nthe reason\n0\n0\n0\n0\n0\n"
    );
    // What went to stderr is counted on its own.
    let out = dir.sh(&format!("({}) >&2", many("no route to the host", 50)), |_| {});
    assert_eq!(
        out.content,
        "exit status: 0\n[stderr]\nno route to the host\n[eva: the line above came 49 more times]\n"
    );
}

/// What looks for secrets does not know half a key.
#[test]
fn a_key_keeps_every_line() {
    let dir = Folder::new();
    let rows = format!("{}\n", "Zq9x".repeat(16)).repeat(25);
    let key = format!("-----BEGIN {0}-----\n{rows}-----END {0}-----\n", "PRIVATE KEY");
    let after = "and so on, in a line that is long enough to count\n";
    std::fs::write(dir.0.join("log"), format!("{key}{}", after.repeat(9))).unwrap();
    let out = dir.sh("cat log", |_| {});
    assert_eq!(out.content, format!("exit status: 0\n{key}{after}[eva: the line above came 8 more times]\n"));
}

#[test]
fn long_lines_and_bytes_that_are_no_text_come_through_as_they_are() {
    let dir = Folder::new();
    let long = "x".repeat(20_000);
    std::fs::write(dir.0.join("long"), format!("{long}\n{long}\nend\n")).unwrap();
    let out = dir.sh("cat long", |ctx| ctx.output_limit = 60_000);
    assert_eq!(out.content, format!("exit status: 0\n{long}\n{long}\nend\n"));
    std::fs::write(dir.0.join("bytes"), [0xff, b'\n', 0xfe, 0, b'a', b'\n']).unwrap();
    let out = dir.sh("cat bytes", |_| {});
    assert_eq!(out.content, "exit status: 0\n\u{fffd}\n\u{fffd}\0a\n");
}

#[test]
fn the_tool_text_says_how_to_start_a_server() {
    let text = RunCommandTool.description();
    let from = text.find("{\"program\"").expect("a call to copy");
    let to = from + text[from..].rfind('}').unwrap() + 1;
    let call: Value = serde_json::from_str(&text[from..to]).unwrap();
    assert_eq!(call, sh("COMMAND > server.log 2>&1 &"));
    assert!(RunCommandTool.compact_description().contains("server.log 2>&1 &"));
}

#[test]
fn find_permission_denied_and_grep_nothing_found_finish_as_done_with_dim_note() {
    use std::os::unix::fs::PermissionsExt;

    let dir = Folder::new();
    std::fs::write(dir.0.join("notes.txt"), "hello world\n").unwrap();

    // grep with no matches: exit 1 -> done with "nothing found".
    let grep_none = dir.call(json!({"program": "grep", "args": ["absent", "notes.txt"]}), |_| {});
    assert!(!grep_none.is_error, "grep exit 1 on no match should not be an error: {grep_none:?}");
    assert_eq!(grep_none.summary, "nothing found");

    // grep on missing file: exit 2 -> real error stays an error.
    let grep_err = dir.call(json!({"program": "grep", "args": ["absent", "no_such_file.txt"]}), |_| {});
    assert!(grep_err.is_error, "grep on missing file must stay an error: {grep_err:?}");

    // find hitting an unreadable folder (skip if running as root where chmod 000 is still readable).
    let locked = dir.0.join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let find_out = dir.call(json!({"program": "find", "args": [".", "-name", "notes.txt"]}), |_| {});
    let find_empty = dir.call(json!({"program": "find", "args": [".", "-name", "never_there"]}), |_| {});
    let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700));
    if find_out.content.contains("exit status: 1") {
        assert!(!find_out.is_error, "find with unreadable folder and matches should not be an error: {find_out:?}");
        assert_eq!(find_out.summary, "some folders could not be opened");
    }
    if find_empty.content.contains("exit status: 1") {
        assert!(!find_empty.is_error, "find with unreadable folder and no matches should not be an error: {find_empty:?}");
        assert_eq!(find_empty.summary, "some folders could not be opened");
    }

    // find on a missing path: real error stays an error.
    let find_err = dir.call(json!({"program": "find", "args": ["does_not_exist"]}), |_| {});
    assert!(find_err.is_error, "find on missing path must stay an error: {find_err:?}");
}

#[test]
fn a_short_command_is_seen_at_once_and_with_all_it_printed() {
    let folder = Folder::new();
    let mut fastest = Duration::MAX;
    for n in 0..200 {
        let begun = Instant::now();
        let out = folder.sh(&format!("echo {n}; echo beside >&2"), |_| {});
        fastest = fastest.min(begun.elapsed());
        assert_eq!(out.content, format!("exit status: 0\n{n}\n[stderr]\nbeside\n"));
    }
    assert!(fastest < Duration::from_millis(20), "{fastest:?}");
}
