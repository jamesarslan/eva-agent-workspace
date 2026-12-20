use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};

use crate::forward::{link_id, record_name, LinkRecord, TunnelRecord};
use crate::host::{ChildHandle, CommandError, CommandOutput, MachineHost, ProcessInfo};
use crate::identity::{
    explain, identifier, is_pq_kex, parse_kex_algorithm, target, validate_port, win_pairing_line,
    win_quote,
};
use crate::remote::{
    is_windows_output, LastCheck, NodeScripts, RemoteOs, POSIX_CHECK_CMD, WIN_DETECT,
    WIN_POWERSHELL,
};
use crate::{Machines, NODE_PORT, NO_SSH, PQ_KEX_OPTION};

type RunHandler = Box<
    dyn Fn(&[String], Option<&[u8]>, Duration) -> Result<CommandOutput, CommandError> + Send + Sync,
>;
type SpawnHandler =
    Box<dyn Fn(&[String], &Path, &FakeState) -> Result<ChildHandle, CommandError> + Send + Sync>;

#[derive(Debug, Clone)]
struct RecordedCommand {
    argv: Vec<String>,
    stdin: Option<Vec<u8>>,
    timeout: Duration,
}

#[derive(Default)]
struct FakeState {
    files: HashMap<PathBuf, Vec<u8>>,
    dirs: Vec<PathBuf>,
    commands: Vec<RecordedCommand>,
    spawns: Vec<(Vec<String>, PathBuf)>,
    run_queue: VecDeque<Result<CommandOutput, CommandError>>,
    run_handler: Option<RunHandler>,
    spawn_handler: Option<SpawnHandler>,
    next_child_id: u64,
    poll_queues: HashMap<u64, VecDeque<Option<i32>>>,
    ended_children: Vec<u64>,
    processes: HashMap<u32, ProcessInfo>,
    ended_pids: Vec<(u32, Duration)>,
    listening_queue: VecDeque<Option<bool>>,
    accepts_queue: VecDeque<bool>,
    probe_target_queue: VecDeque<bool>,
    busy_ports: Vec<u16>,
    ephemeral_port: u16,
    port_exhausted: bool,
    sleep_calls: Vec<u64>,
    now_secs: u64,
}

struct FakeHost {
    state: Mutex<FakeState>,
}

impl FakeHost {
    fn new() -> Self {
        Self {
            state: Mutex::new(FakeState {
                ephemeral_port: 41000,
                now_secs: 1_700_000_000,
                ..Default::default()
            }),
        }
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut FakeState) -> R) -> R {
        f(&mut self.state.lock().unwrap())
    }

    fn push_run(&self, res: Result<CommandOutput, CommandError>) {
        self.with_state(|s| s.run_queue.push_back(res));
    }

    fn write_raw(&self, path: &Path, bytes: &[u8]) {
        self.with_state(|s| {
            s.files.insert(path.to_path_buf(), bytes.to_vec());
        });
    }

    fn read_json(&self, path: &Path) -> Value {
        self.with_state(|s| {
            s.files
                .get(path)
                .and_then(|b| serde_json::from_slice(b).ok())
                .unwrap_or_else(|| json!({}))
        })
    }

    fn commands(&self) -> Vec<RecordedCommand> {
        self.with_state(|s| s.commands.clone())
    }
}

impl MachineHost for FakeHost {
    fn run_command(
        &self,
        argv: &[String],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<CommandOutput, CommandError> {
        let mut s = self.state.lock().unwrap();
        s.commands.push(RecordedCommand {
            argv: argv.to_vec(),
            stdin: stdin.map(|b| b.to_vec()),
            timeout,
        });
        if let Some(res) = s.run_queue.pop_front() {
            return res;
        }
        if let Some(handler) = s.run_handler.as_ref() {
            return handler(argv, stdin, timeout);
        }
        panic!("unexpected run_command: {argv:?}");
    }

    fn spawn_forward(
        &self,
        argv: &[String],
        stderr_log: &Path,
    ) -> Result<ChildHandle, CommandError> {
        let mut s = self.state.lock().unwrap();
        s.spawns.push((argv.to_vec(), stderr_log.to_path_buf()));
        if let Some(handler) = s.spawn_handler.take() {
            let res = handler(argv, stderr_log, &s);
            s.spawn_handler = Some(handler);
            return res;
        }
        s.next_child_id += 1;
        let id = s.next_child_id;
        Ok(ChildHandle {
            id,
            pid: 10_000 + id as u32,
        })
    }

    fn poll_child(&self, child: &ChildHandle) -> Option<i32> {
        let mut s = self.state.lock().unwrap();
        if let Some(q) = s.poll_queues.get_mut(&child.id) {
            if let Some(val) = q.pop_front() {
                return val;
            }
        }
        None
    }

    fn end_child(&self, child: &ChildHandle, _grace: Duration) {
        self.state.lock().unwrap().ended_children.push(child.id);
    }

    fn inspect_process(&self, pid: u32) -> Option<ProcessInfo> {
        self.state.lock().unwrap().processes.get(&pid).cloned()
    }

    fn end_pid(&self, pid: u32, grace: Duration) {
        self.state.lock().unwrap().ended_pids.push((pid, grace));
    }

    fn bind_free_port(&self, preferred: Option<u16>) -> Result<u16, String> {
        let mut s = self.state.lock().unwrap();
        if s.port_exhausted {
            return Err(
                "This computer has no free loopback port; close some programs, then retry."
                    .to_string(),
            );
        }
        if let Some(p) = preferred {
            if p >= 1024 && !s.busy_ports.contains(&p) {
                return Ok(p);
            }
        }
        loop {
            let candidate = s.ephemeral_port;
            s.ephemeral_port = s.ephemeral_port.saturating_add(1);
            if !s.busy_ports.contains(&candidate) {
                return Ok(candidate);
            }
        }
    }

    fn pid_listening_on_port(&self, _pid: u32, _port: u16) -> Option<bool> {
        self.state
            .lock()
            .unwrap()
            .listening_queue
            .pop_front()
            .unwrap_or(Some(true))
    }

    fn port_accepts(&self, _port: u16) -> bool {
        self.state
            .lock()
            .unwrap()
            .accepts_queue
            .pop_front()
            .unwrap_or(false)
    }

    fn probe_forward_target(&self, _local_port: u16, _stderr_log: &Path) -> bool {
        self.state
            .lock()
            .unwrap()
            .probe_target_queue
            .pop_front()
            .unwrap_or(true)
    }

    fn read_file(&self, path: &Path) -> Result<Vec<u8>, io::Error> {
        self.state
            .lock()
            .unwrap()
            .files
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))
    }

    fn write_file_atomic(&self, path: &Path, bytes: &[u8]) -> Result<(), io::Error> {
        self.state
            .lock()
            .unwrap()
            .files
            .insert(path.to_path_buf(), bytes.to_vec());
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> Result<(), io::Error> {
        self.state.lock().unwrap().files.remove(path);
        Ok(())
    }

    fn ensure_private_dir(&self, path: &Path) -> Result<(), io::Error> {
        self.state.lock().unwrap().dirs.push(path.to_path_buf());
        Ok(())
    }

    fn file_exists(&self, path: &Path) -> bool {
        self.state.lock().unwrap().files.contains_key(path)
    }

    fn list_tunnel_files(&self, dir: &Path) -> Result<Vec<PathBuf>, io::Error> {
        let s = self.state.lock().unwrap();
        let mut out: Vec<PathBuf> = s
            .files
            .keys()
            .filter(|p| {
                p.parent() == Some(dir)
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .map(|n| n.starts_with("tunnel") && n.ends_with(".json"))
                        .unwrap_or(false)
            })
            .cloned()
            .collect();
        out.sort();
        Ok(out)
    }

    fn now_unix_secs(&self) -> u64 {
        self.state.lock().unwrap().now_secs
    }

    fn sleep_ms(&self, millis: u64) {
        self.state.lock().unwrap().sleep_calls.push(millis);
    }
}

fn batch_args() -> Vec<String> {
    [
        "ssh",
        "-o",
        "ConnectTimeout=7",
        "-o",
        "ServerAliveInterval=20",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn done(code: i32, out: &[u8], err: &[u8]) -> Result<CommandOutput, CommandError> {
    Ok(CommandOutput {
        exit_code: code,
        stdout: out.to_vec(),
        stderr: err.to_vec(),
    })
}

fn make_machines() -> Machines<FakeHost> {
    Machines::with_scripts(
        PathBuf::from("/fake-data"),
        FakeHost::new(),
        NodeScripts {
            posix_node: b"# posix-node-script\n".to_vec(),
            windows_node: "# win-node-script\n".to_string(),
        },
    )
}

fn decode_feed(data: &[u8]) -> String {
    let line = std::str::from_utf8(data).expect("ascii feed");
    assert!(line.ends_with('\n'));
    assert_eq!(line.matches('\n').count(), 1);
    let payload = line
        .split_once("FromBase64String('")
        .unwrap()
        .1
        .split_once("')")
        .unwrap()
        .0;
    String::from_utf8(B64.decode(payload).unwrap()).unwrap()
}

fn decode_encoded(command: &str) -> String {
    let b64 = command.rsplit_once(' ').unwrap().1;
    let raw = B64.decode(b64).unwrap();
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16(&units).unwrap()
}

fn unquote_ps(literal: &str) -> String {
    const QUOTES: &[char] = &['\'', '\u{2018}', '\u{2019}', '\u{201a}', '\u{201b}'];
    let chars: Vec<char> = literal.chars().collect();
    assert!(QUOTES.contains(&chars[0]), "not quoted: {literal}");
    let mut out = String::new();
    let mut i = 1;
    while i < chars.len() {
        let c = chars[i];
        if QUOTES.contains(&c) {
            if i + 1 < chars.len() && QUOTES.contains(&chars[i + 1]) {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            assert_eq!(i, chars.len() - 1, "trailing text in {literal}");
            return out;
        }
        out.push(c);
        i += 1;
    }
    panic!("unterminated: {literal}");
}

// --- Translated reference tests from test_machines.py ---

#[test]
fn test_ssh_arguments_unchanged() {
    let m = make_machines();
    assert_eq!(m.ssh_args("user@box", false).unwrap(), batch_args());
    let key = m.identity("user@box").unwrap();
    m.host().write_raw(&key, b"k");
    assert_eq!(
        m.ssh_args("user@box", true).unwrap(),
        vec![
            "ssh",
            "-o",
            "ConnectTimeout=7",
            "-o",
            "ServerAliveInterval=20",
            "-i",
            &key.to_string_lossy(),
        ]
    );
    let mut want = batch_args();
    want.push("-i".to_string());
    want.push(key.to_string_lossy().into_owned());
    assert_eq!(m.ssh_args("user@box", false).unwrap(), want);
}

#[test]
fn test_batch_ssh_argv_adds_evas_key_when_present_and_creates_no_folder() {
    let m = make_machines();
    let key = PathBuf::from("/fake-data")
        .join("ssh")
        .join(identifier("user@box").unwrap())
        .join("workbench_ed25519");

    // No key yet: the plain batch options, and no `-i`.
    assert_eq!(m.batch_ssh_argv("user@box").unwrap(), batch_args());

    // With Eva's key for this machine: the same options plus `-i <key>`.
    m.host().write_raw(&key, b"k");
    let mut want = batch_args();
    want.push("-i".to_string());
    want.push(key.to_string_lossy().into_owned());
    assert_eq!(m.batch_ssh_argv("user@box").unwrap(), want);

    // Neither call created the per-machine key folder, and nothing ran.
    assert!(m.host().with_state(|s| s.dirs.is_empty()));
    assert!(m.host().commands().is_empty());

    // The saved port and the post-quantum rule are carried like in `ssh_args`.
    m.save_with_port("Lab", "user@box", Some(2222)).unwrap();
    m.set_require_pq_kex("user@box", true).unwrap();
    assert_eq!(
        m.batch_ssh_argv("user@box").unwrap(),
        m.ssh_args("user@box", false).unwrap()
    );

    // A target that is not an alias or user@hostname is refused.
    assert!(m.batch_ssh_argv("-oProxyCommand=x").is_err());
}

#[test]
fn test_save_trims_host_and_validates_target() {
    let m = make_machines();
    let saved = m.save(" Lab ", " user@box ").unwrap();
    assert_eq!(saved, "user@box");
    assert_eq!(
        m.labels(),
        BTreeMap::from([("user@box".to_string(), "Lab".to_string())])
    );
    for bad in ["", "a b", "-oProxyCommand=x", "@box", "user@"] {
        let err = m.save("X", bad).unwrap_err();
        assert!(err.message().contains("SSH config alias"), "got {err}");
    }
    m.save("", "other").unwrap();
    assert_eq!(m.labels()["other"], "other");
    let long_label = "a".repeat(120);
    m.save(&long_label, "third").unwrap();
    assert_eq!(m.labels()["third"].len(), 80);
}

#[test]
fn test_explain_maps_failures() {
    let changed = "@@@ WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED! @@@\nHost key verification failed.";
    let busy = "bind [127.0.0.1]:8888: Address already in use\nchannel_setup_fwd_listener_tcpip: cannot listen to port: 8888\nCould not request local forwarding.";
    let denied = "[Errno 13] Permission denied: '/home/u/.local'";
    let old = "  File \"<stdin>\", line 230\n    if p := pid():\nSyntaxError: invalid syntax";

    let cases = [
        (255, changed, "The host key of box has changed; if that machine"),
        (255, "Host key verification failed.", "use Pair through SSH once"),
        (255, "Received disconnect: Too many authentication failures", "add IdentitiesOnly yes"),
        (255, "user@box: Permission denied (publickey,password).", "box refused the login; pair"),
        (255, "ssh: Could not resolve hostname box: nodename nor servname", "The name box could not be found"),
        (255, "ssh: connect to host box port 22: Connection refused", "refused the SSH connection"),
        (255, busy, "SSH could not open the local forward for box"),
        (255, "Could not request local forwarding.", "SSH could not open the local forward for box"),
        (255, "ssh: connect to host box port 22: Operation timed out", "box did not answer"),
        (255, "ssh: connect to host box port 22: No route to host", "box did not answer"),
        (255, "connect: Network is unreachable", "box did not answer"),
        (255, "first\nkex_exchange_identification: read: reset", "SSH to box failed (kex_exchange_identification: read: reset); check pairing"),
        (255, "", "SSH to box failed; check pairing, the host key and the SSH port, then retry."),
        (127, "bash: line 1: python3: command not found", "python3 was not found on box; install Python 3.8"),
        (1, "zsh:1: command not found: python3", "python3 was not found on box"),
        (1, "sh: 1: python3: not found", "python3 was not found on box"),
        (1, "xcode-select: note: No developer tools were found.", "run xcode-select --install on that Mac"),
        (1, old, "The python3 on box is older than 3.8"),
        (1, "", "The command on box failed without a message; use Check connection"),
    ];
    for (code, err, want) in cases {
        let got = explain("box", code, err);
        assert!(got.contains(want), "code={code} err={err:?} got={got:?}");
    }
    assert_eq!(explain("box", 1, denied), denied);
    assert_eq!(explain("box", 1, &"x".repeat(700)), "x".repeat(650));

    let notice = concat!(
        "** WARNING: connection is not using a post-quantum key exchange algorithm.\n",
        "** This session may be vulnerable to \"store now, decrypt later\" attacks.\n",
        "** The server may need to be upgraded. See https://openssh.com/pq.html\n",
    );
    assert_eq!(explain("box", 1, &format!("{notice}{denied}")), denied);
    assert!(explain("box", 1, notice).contains("failed without a message"));
    assert_eq!(
        explain("box", 255, notice),
        "SSH to box failed; check pairing, the host key and the SSH port, then retry."
    );
    assert!(explain(
        "box",
        255,
        &format!("{notice}client_loop: send disconnect: Broken pipe\n")
    )
    .contains("(client_loop: send disconnect: Broken pipe)"));
}

#[test]
fn test_execute_parses_last_line_and_maps_errors() {
    let m = make_machines();
    m.host().push_run(done(0, b"motd line\n{\"a\": 1}\n\n", b""));
    assert_eq!(
        m.execute("box", Some(b"src"), "python3 -", 90).unwrap(),
        json!({"a": 1})
    );
    let cmds = m.host().commands();
    let mut want_argv = batch_args();
    want_argv.extend(["box".to_string(), "python3 -".to_string()]);
    assert_eq!(cmds[0].argv, want_argv);
    assert_eq!(cmds[0].stdin.as_deref(), Some(b"src".as_slice()));
    assert_eq!(cmds[0].timeout, Duration::from_secs(90));

    m.host().push_run(done(0, b"{\"a\": 1}\n", b""));
    assert_eq!(m.run("box", "probe", 20, "").unwrap(), json!({"a": 1}));
    let cmds = m.host().commands();
    assert_eq!(cmds[1].argv.last().unwrap(), "python3 - probe");
    assert_eq!(
        cmds[1].stdin.as_deref(),
        Some(b"# posix-node-script\n".as_slice())
    );

    // Exit 255 -> Unreachable
    m.host()
        .push_run(done(255, b"", b"Host key verification failed."));
    let err = m.run("box", "probe", 20, "").unwrap_err();
    assert!(err.is_unreachable());
    assert!(err.message().contains("Pair through SSH"));

    // Exit 1 -> Message (not Unreachable); mark host posix so _either does not re-detect
    m.update_system("box", |r| r.os = Some(RemoteOs::Posix))
        .unwrap();
    m.host()
        .push_run(done(1, b"", b"This machine needs 13 GiB of free disk space."));
    let err = m.run("box", "start", 20, "").unwrap_err();
    assert!(!err.is_unreachable());
    assert!(err.message().contains("13 GiB"));

    // Timeout -> Unreachable
    m.host().push_run(Err(CommandError::Timeout));
    let err = m.run("box", "probe", 20, "").unwrap_err();
    assert!(err.is_unreachable());
    assert!(err.message().contains("within 20 seconds"));

    // Invalid JSON / empty / deeply nested -> could not read
    let deep = vec![b'['; 100_000];
    for bad in [b"hello\n".as_slice(), b"".as_slice(), deep.as_slice()] {
        m.host().push_run(done(0, bad, b""));
        let err = m.run("box", "probe", 20, "").unwrap_err();
        assert!(!err.is_unreachable());
        assert!(err.message().contains("could not read"));
    }

    // Missing ssh -> NO_SSH
    m.host().push_run(Err(CommandError::NotFound));
    let err = m.run("box", "probe", 20, "").unwrap_err();
    assert_eq!(err.message(), NO_SSH);
}

#[test]
fn test_forward_reuses_live_record_and_prefers_saved_port() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    let path = folder.join("tunnel.json");
    m.host().write_raw(
        &path,
        serde_json::to_vec(&json!({"pid": 1, "born": 1.0, "port": 40111}))
            .unwrap()
            .as_slice(),
    );
    m.host().with_state(|s| {
        s.processes.insert(
            1,
            ProcessInfo {
                pid: 1,
                name: "ssh".to_string(),
                create_time_secs: 1.0,
                is_zombie: false,
            },
        );
    });
    assert_eq!(m.forward("box", NODE_PORT, None).unwrap(), 40111);
    assert!(m.host().with_state(|s| s.spawns.is_empty()));

    // Now the saved process is gone: forward must prefer saved port 40111.
    m.host().with_state(|s| {
        s.processes.clear();
        s.processes.insert(
            10_001,
            ProcessInfo {
                pid: 10_001,
                name: "ssh".to_string(),
                create_time_secs: 50.5,
                is_zombie: false,
            },
        );
        s.listening_queue.push_back(Some(true));
    });
    assert_eq!(m.forward("box", NODE_PORT, None).unwrap(), 40111);
    let (argv, log_path) = m.host().with_state(|s| s.spawns[0].clone());
    let mut want = batch_args();
    want.extend([
        "-NT".to_string(),
        "-o".to_string(),
        "ExitOnForwardFailure=yes".to_string(),
        "-L".to_string(),
        "127.0.0.1:40111:127.0.0.1:10542".to_string(),
        "box".to_string(),
    ]);
    assert_eq!(argv, want);
    assert_eq!(log_path, path.with_extension("log"));

    let rec = m.host().read_json(&path);
    assert_eq!(rec["port"], 40111);
    assert_eq!(rec["remote"], 10542);
    assert_eq!(rec["pid"], 10_001);
    assert_eq!(rec["born"], 50.5);
}

#[test]
fn test_forward_replaces_a_forward_to_another_port() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    let path = folder.join("tunnel.json");
    m.host().write_raw(
        &path,
        serde_json::to_vec(&json!({"pid": 7, "born": 2.0, "port": 40111, "remote": 9000}))
            .unwrap()
            .as_slice(),
    );
    m.host().with_state(|s| {
        s.processes.insert(
            7,
            ProcessInfo {
                pid: 7,
                name: "ssh".to_string(),
                create_time_secs: 2.0,
                is_zombie: false,
            },
        );
        // Unknown listener state -> falls back to port_accepts: first false, then true.
        s.listening_queue.push_back(None);
        s.listening_queue.push_back(None);
        s.accepts_queue.push_back(false);
        s.accepts_queue.push_back(true);
    });
    assert_eq!(
        m.forward("box", NODE_PORT, Some("tunnel.json")).unwrap(),
        40111
    );
    assert_eq!(
        m.host().with_state(|s| s.ended_pids.clone()),
        vec![(7, Duration::from_secs(3))]
    );
    assert_eq!(m.host().read_json(&path)["remote"], 10542);
}

#[test]
fn test_forward_uses_one_record_per_attached_port() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    m.host().with_state(|s| {
        s.listening_queue.push_back(Some(true));
        s.listening_queue.push_back(Some(true));
    });
    let p1 = m.forward("box", 11434, None).unwrap();
    let p2 = m.forward("box", NODE_PORT, None).unwrap();
    assert!(p1 >= 1024 && p2 >= 1024);
    assert_eq!(
        m.host().read_json(&folder.join("tunnel-11434.json"))["remote"],
        11434
    );
    assert_eq!(m.host().read_json(&folder.join("tunnel.json"))["remote"], 10542);
}

#[test]
fn test_forward_reports_reason_when_ssh_exits() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    let log = folder.join("tunnel-11434.log");
    m.host().write_raw(&log, b"user@box: Permission denied (publickey).\n");
    m.host().with_state(|s| {
        s.poll_queues.insert(1, VecDeque::from([Some(255)]));
    });
    let err = m
        .forward("box", 11434, Some("tunnel-11434.json"))
        .unwrap_err();
    assert!(err.is_unreachable());
    assert!(err.message().contains("refused the login"));

    let rec = m.host().read_json(&folder.join("tunnel-11434.json"));
    assert!(rec.get("pid").is_none());
    assert!(rec.get("born").is_none());
    assert_eq!(rec["remote"], 11434);
    assert!(rec["port"].is_u64());

    // Missing ssh -> NO_SSH
    m.host().with_state(|s| {
        s.spawn_handler = Some(Box::new(|_, _, _| Err(CommandError::NotFound)));
    });
    let err = m
        .forward("box", 11434, Some("tunnel-11434.json"))
        .unwrap_err();
    assert_eq!(err.message(), NO_SSH);
}

#[test]
fn test_forward_rejects_a_port_another_program_answers_on() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    m.host().with_state(|s| {
        // First poll (before connect) -> None; second poll (after port_accepts) -> Some(255)
        // Third poll (next loop iter) -> Some(255) -> Unreachable
        s.poll_queues
            .insert(1, VecDeque::from([None, Some(255), Some(255)]));
        s.listening_queue.push_back(None);
        s.accepts_queue.push_back(true);
    });
    let err = m.forward("box", 11434, None).unwrap_err();
    assert!(err.is_unreachable());
    let rec = m.host().read_json(&folder.join("tunnel-11434.json"));
    assert!(rec.get("pid").is_none());
}

#[test]
fn test_forward_gives_up_after_ten_seconds() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    m.host().with_state(|s| {
        for _ in 0..50 {
            s.listening_queue.push_back(Some(false));
        }
    });
    let err = m.forward("box", 11434, None).unwrap_err();
    assert!(err.is_unreachable());
    assert!(err.message().contains("within 10 seconds"));
    assert_eq!(m.host().with_state(|s| s.sleep_calls.len()), 50);
    assert_eq!(m.host().with_state(|s| s.ended_children.clone()), vec![1]);
    let rec = m.host().read_json(&folder.join("tunnel-11434.json"));
    assert!(rec.get("pid").is_none());
}

#[test]
fn test_free_port_skips_busy_port() {
    let m = make_machines();
    m.host().with_state(|s| s.busy_ports.push(41000));
    let got = m.free_port(Some(41000)).unwrap();
    assert_ne!(got, 41000);
    assert!(got >= 1024);

    // Privileged port (< 1024) is ignored
    let got2 = m.free_port(Some(80)).unwrap();
    assert!(got2 >= 1024);

    // Available preferred port is returned
    assert_eq!(m.free_port(Some(42000)).unwrap(), 42000);

    // Exhausted ports -> plain-language error
    m.host().with_state(|s| s.port_exhausted = true);
    let err = m.free_port(Some(42000)).unwrap_err();
    assert!(err.message().contains("no free loopback port"));
}

#[test]
fn test_owned_tunnel_rejects_zombies_and_bad_records() {
    let m = make_machines();
    for bad in [
        TunnelRecord::default(),
        TunnelRecord {
            pid: Some(0),
            born: Some(5.0),
            ..Default::default()
        },
        TunnelRecord {
            pid: Some(9),
            born: Some(f64::NAN),
            ..Default::default()
        },
        TunnelRecord {
            pid: Some(9),
            born: None,
            ..Default::default()
        },
    ] {
        assert!(m.owned_tunnel(&bad).is_none());
    }

    // Zombie ssh -> rejected
    m.host().with_state(|s| {
        s.processes.insert(
            9,
            ProcessInfo {
                pid: 9,
                name: "ssh".to_string(),
                create_time_secs: 5.0,
                is_zombie: true,
            },
        );
    });
    let rec = TunnelRecord {
        pid: Some(9),
        born: Some(5.0),
        ..Default::default()
    };
    assert!(m.owned_tunnel(&rec).is_none());

    // Live ssh with matching birth time -> owned
    m.host().with_state(|s| {
        s.processes.get_mut(&9).unwrap().is_zombie = false;
    });
    assert!(m.owned_tunnel(&rec).is_some());

    // Wrong birth time -> rejected
    assert!(m
        .owned_tunnel(&TunnelRecord {
            pid: Some(9),
            born: Some(6.0),
            ..Default::default()
        })
        .is_none());

    // Different process name -> rejected (never kill foreign process)
    m.host().with_state(|s| {
        s.processes.get_mut(&9).unwrap().name = "python".to_string();
    });
    assert!(m.owned_tunnel(&rec).is_none());

    // Windows ssh.exe -> accepted
    m.host().with_state(|s| {
        s.processes.get_mut(&9).unwrap().name = "SSH.EXE".to_string();
    });
    assert!(m.owned_tunnel(&rec).is_some());
}

#[test]
fn test_disconnect_keeps_the_port_for_the_next_forward() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    m.host().write_raw(
        &folder.join("tunnel.json"),
        &serde_json::to_vec(&json!({"pid": 1, "born": 1.0, "port": 40111})).unwrap(),
    );
    m.host().write_raw(
        &folder.join("tunnel-11434.json"),
        &serde_json::to_vec(&json!({"pid": 2, "born": 1.0, "port": 40222, "remote": 11434}))
            .unwrap(),
    );
    m.host().write_raw(
        &folder.join("tunnel-8000.json"),
        &serde_json::to_vec(&json!({"pid": 3, "born": 1.0})).unwrap(),
    );
    m.host().with_state(|s| {
        for pid in [1, 2, 3] {
            s.processes.insert(
                pid,
                ProcessInfo {
                    pid,
                    name: "ssh".to_string(),
                    create_time_secs: 1.0,
                    is_zombie: false,
                },
            );
        }
    });

    m.disconnect("box", Some("tunnel-11434.json")).unwrap();
    assert_eq!(
        m.host().with_state(|s| s.ended_pids.clone()),
        vec![(2, Duration::from_secs(3))]
    );
    assert_eq!(
        m.host().read_json(&folder.join("tunnel-11434.json")),
        json!({"port": 40222, "remote": 11434})
    );
    assert!(m.host().read_json(&folder.join("tunnel.json")).get("pid").is_some());

    m.disconnect("box", None).unwrap();
    assert_eq!(
        m.host().read_json(&folder.join("tunnel.json")),
        json!({"port": 40111})
    );
    assert!(!m.host().file_exists(&folder.join("tunnel-8000.json")));

    // Missing tunnel record is a no-op
    m.disconnect("box", Some("tunnel-9.json")).unwrap();
    assert!(!m.host().file_exists(&folder.join("tunnel-9.json")));
}

#[test]
fn test_links_ignore_damaged_rows() {
    let m = make_machines();
    let good = json!({
        "host": "box",
        "remote_port": 11434,
        "managed": false,
        "kind": "ollama",
        "base_path": "/v1"
    });
    m.host().write_raw(
        &m.links_path(),
        &serde_json::to_vec(&json!({
            "a": good,
            "b": "junk",
            "c": {"host": "bad host", "remote_port": 1},
            "d": {"host": "box", "remote_port": "1"},
            "e": {"host": "box"},
        }))
        .unwrap(),
    );
    let got = m.links();
    assert_eq!(got.len(), 1);
    assert_eq!(
        got["a"],
        LinkRecord {
            host: "box".to_string(),
            remote_port: 11434,
            managed: false,
            kind: "ollama".to_string(),
            base_path: "/v1".to_string(),
        }
    );

    m.host().write_raw(&m.links_path(), b"not json");
    assert!(m.links().is_empty());
    m.host().write_raw(&m.links_path(), b"[1]");
    assert!(m.links().is_empty());

    // Known SHA-256 prefix of "box:11434"
    let id = link_id("box", 11434).unwrap();
    assert_eq!(id.len(), 16);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(record_name(&got["a"]), "tunnel-11434.json");
    let mut managed = got["a"].clone();
    managed.managed = true;
    assert_eq!(record_name(&managed), "tunnel.json");
}

#[test]
fn test_drop_forward_leaves_other_tunnels_and_cleans_link() {
    let m = make_machines();
    let folder = m.identity("box").unwrap().parent().unwrap().to_path_buf();
    let ident = link_id("box", 11434).unwrap();
    m.set_link(
        &ident,
        Some(LinkRecord {
            host: "box".to_string(),
            remote_port: 11434,
            managed: false,
            kind: "ollama".to_string(),
            base_path: "/v1".to_string(),
        }),
    )
    .unwrap();
    m.host().write_raw(
        &folder.join("tunnel-11434.json"),
        &serde_json::to_vec(&json!({"port": 40333, "remote": 11434})).unwrap(),
    );
    m.host()
        .write_raw(&folder.join("tunnel-11434.log"), b"log");
    m.host().write_raw(
        &folder.join("tunnel.json"),
        &serde_json::to_vec(&json!({"port": 40111, "remote": 10542})).unwrap(),
    );

    m.drop_forward("box", 11434).unwrap();
    assert!(m.links().is_empty());
    assert!(!m.host().file_exists(&folder.join("tunnel-11434.json")));
    assert!(!m.host().file_exists(&folder.join("tunnel-11434.log")));
    assert!(m.host().file_exists(&folder.join("tunnel.json")));
    assert!(m.host().commands().is_empty());
}

#[test]
fn test_pairing_line_creates_the_key_without_a_terminal() {
    let m = make_machines();
    let key = m.identity("box").unwrap();
    let pub_key = key.with_extension("pub");
    let key_clone = key.clone();
    let pub_clone = pub_key.clone();
    m.host().push_run(done(0, b"", b""));
    // Simulate ssh-keygen writing the key files when called
    // Since FakeHost::push_run doesn't mutate files, use a custom run_handler:
    m.host().with_state(|s| {
        s.run_queue.clear();
        let files_ptr = key_clone.clone();
        let pub_ptr = pub_clone.clone();
        s.run_handler = Some(Box::new(move |argv, stdin, _| {
            assert_eq!(argv[0], "ssh-keygen");
            assert!(stdin.is_none());
            assert_eq!(argv.last().unwrap(), &files_ptr.to_string_lossy());
            let _ = &pub_ptr;
            done(0, b"", b"")
        }));
    });
    // Pre-populate the .pub file as if ssh-keygen created it, and trigger keygen once
    let line = {
        m.host().write_raw(&pub_key, b"ssh-ed25519 AAAAnew c\n");
        let l = m.pairing_line("box").unwrap();
        // Mark private key created so second call does not re-run ssh-keygen
        m.host().write_raw(&key, b"private");
        l
    };
    assert_eq!(m.pairing_line("box").unwrap(), line);
    assert_eq!(m.host().commands().len(), 1);
    assert_eq!(
        line,
        "umask 077; mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys && \
(grep -qxF 'ssh-ed25519 AAAAnew c' ~/.ssh/authorized_keys || \
{ [ -z \"$(tail -c1 ~/.ssh/authorized_keys)\" ] || echo >> ~/.ssh/authorized_keys; \
printf '%s\\n' 'ssh-ed25519 AAAAnew c' >> ~/.ssh/authorized_keys; })"
    );

    // Missing ssh-keygen -> NO_SSH
    m.host().push_run(Err(CommandError::NotFound));
    let err = m.pairing_line("other").unwrap_err();
    assert_eq!(err.message(), NO_SSH);
}

// --- Translated reference tests from test_windows_machines.py ---

#[test]
fn test_win_quote_round_trips_hostile_text_and_rejects_control_chars() {
    let hostile = [
        "plain",
        "with space",
        "it's",
        "\u{2018}smart\u{2019} \u{201a}quotes\u{201b}",
        "$(Remove-Item C:\\ -Recurse)",
        "$env:USERPROFILE",
        "`n backtick `$x",
        "a; Stop-Computer; b",
        "a & calc & b",
        "a | Out-File x",
        "\"double\" quotes",
        "%OS% %PATH%",
        "[1] *wild?",
        "C:\\Users\\me\\It's $x `y; & \u{2019}q",
        "'",
        "''",
        "",
    ];
    for text in hostile {
        let quoted = win_quote(text).unwrap();
        assert_eq!(unquote_ps(&quoted), text);
    }
    for bad in ["a\nb", "a\rb", "a\0b", "a\x1bb"] {
        let err = win_quote(bad).unwrap_err();
        assert!(err.message().contains("single-line"));
    }
}

#[test]
fn test_win_pairing_line_quotes_key() {
    let key = "ssh-ed25519 AAAAC3Nz agent-workbench-'x'";
    let line = win_pairing_line(key).unwrap();
    assert!(line.starts_with("powershell -NoProfile -ExecutionPolicy Bypass -EncodedCommand "));
    let script = decode_encoded(&line);
    let first = script.lines().next().unwrap();
    assert_eq!(unquote_ps(first.split_once(" = ").unwrap().1), key);
    assert!(script.contains("administrators_authorized_keys"));
}

#[test]
fn test_detect_reads_both_windows_shells() {
    assert!(is_windows_output("Windows_NT $env:OS\r\n"));
    assert!(is_windows_output("%OS%\r\nWindows_NT\r\n"));
    assert!(!is_windows_output("%OS% :OS\n"));
    assert!(!is_windows_output(""));
}

#[test]
fn test_detect_stores_the_system() {
    let m = make_machines();
    m.host().push_run(done(0, b"Windows_NT $env:OS\r\n", b""));
    assert_eq!(m.detect("me@win").unwrap(), RemoteOs::Windows);
    assert_eq!(m.host().commands()[0].argv.last().unwrap(), WIN_DETECT);

    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    assert_eq!(m.detect("me@linux").unwrap(), RemoteOs::Posix);
    assert!(m.windows("me@win"));
    assert!(!m.windows("me@linux"));
    assert!(!m.windows("me@never"));

    // Non-255 error (e.g. csh) falls back to posix
    m.host()
        .push_run(done(1, b"", b"csh: Undefined variable"));
    assert_eq!(m.detect("me@csh").unwrap(), RemoteOs::Posix);

    // Unreachable propagates and is not stored
    m.host()
        .push_run(done(255, b"", b"ssh: connect to host me@down: Connection refused"));
    let err = m.detect("me@down").unwrap_err();
    assert!(err.is_unreachable());
    assert!(!m.systems().contains_key("me@down"));
}

#[test]
fn test_run_uses_powershell_on_windows() {
    let m = make_machines();
    m.update_system("me@win", |r| {
        r.os = Some(RemoteOs::Windows);
        r.shell = Some("pwsh".to_string());
    })
    .unwrap();
    m.host().push_run(done(0, b"{\"ok\": 1}\n", b""));
    assert_eq!(
        m.run("me@win", "start", 3600, "PLAN").unwrap(),
        json!({"ok": 1})
    );
    let cmd = &m.host().commands()[0];
    assert_eq!(cmd.argv.last().unwrap(), WIN_POWERSHELL);
    assert_eq!(cmd.timeout, Duration::from_secs(3600));
    let script = decode_feed(cmd.stdin.as_deref().unwrap());
    assert!(script.starts_with("$Action = 'start'\n$Arg = 'PLAN'\n"));
}

#[test]
fn test_unchecked_windows_machine_is_detected_when_posix_fails() {
    let m = make_machines();
    // 1. POSIX run fails (exit 1)
    m.host().push_run(done(
        1,
        b"",
        b"'python3' is not recognized as an internal or external command",
    ));
    // 2. Auto-detect answers Windows_NT
    m.host().push_run(done(0, b"Windows_NT $env:OS\r\n", b""));
    // 3. Windows PowerShell retry succeeds
    m.host().push_run(done(0, b"{\"running\": false}\n", b""));
    assert_eq!(
        m.run("me@win", "probe", 20, "").unwrap(),
        json!({"running": false})
    );
    let cmds = m.host().commands();
    assert_eq!(cmds[0].argv.last().unwrap(), "python3 - probe");
    assert_eq!(cmds[1].argv.last().unwrap(), WIN_DETECT);
    assert_eq!(cmds[2].argv.last().unwrap(), WIN_POWERSHELL);

    // Next run goes directly to PowerShell without re-detecting
    m.host().push_run(done(0, b"{\"running\": true}\n", b""));
    assert_eq!(
        m.run("me@win", "probe", 20, "").unwrap(),
        json!({"running": true})
    );
    assert_eq!(m.host().commands().len(), 4);
    assert_eq!(m.host().commands()[3].argv.last().unwrap(), WIN_POWERSHELL);

    // A POSIX machine already checked is not detected again on failure
    m.update_system("me@linux", |r| r.os = Some(RemoteOs::Posix))
        .unwrap();
    m.host().push_run(done(1, b"", b"boom"));
    let err = m.run("me@linux", "probe", 20, "").unwrap_err();
    assert!(err.message().contains("boom"));
    assert_eq!(m.host().commands().len(), 5);
}

#[test]
fn test_check_records_shell_and_python_on_windows() {
    let m = make_machines();
    let info = json!({
        "os": "windows",
        "shell": "pwsh",
        "python": "3.12.10",
        "gpu_vendor": "nvidia",
        "gpu_gib": 31.8,
        "ram_gib": 61.4,
        "managed": true
    });
    m.host().push_run(done(
        0,
        b"Windows_NT $env:OS\r\n",
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));
    m.host().push_run(done(
        0,
        format!("{info}\n").as_bytes(),
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));
    let res = m.check("me@win").unwrap();
    assert_eq!(res.info["shell"], "pwsh");
    assert_eq!(res.kex_algorithm.as_deref(), Some("mlkem768x25519-sha256"));
    assert!(res.pq_kex);
    let rec = m.system("me@win").unwrap();
    assert_eq!(rec.os, Some(RemoteOs::Windows));
    assert_eq!(rec.shell.as_deref(), Some("pwsh"));
    assert_eq!(rec.python.as_deref(), Some("3.12.10"));
}

// --- New tests for Post-Quantum Key Exchange ---

#[test]
fn test_parse_kex_algorithm_and_is_pq_kex() {
    assert_eq!(
        parse_kex_algorithm(
            "debug1: SSH2_MSG_KEXINIT sent\n\
             debug1: kex: algorithm: mlkem768x25519-sha256\n\
             debug1: kex: host key algorithm: ssh-ed25519\n"
        )
        .as_deref(),
        Some("mlkem768x25519-sha256")
    );
    assert_eq!(
        parse_kex_algorithm("debug1: kex: algorithm: sntrup761x25519-sha512\r\n").as_deref(),
        Some("sntrup761x25519-sha512")
    );
    assert_eq!(
        parse_kex_algorithm("debug1: kex: algorithm: curve25519-sha256\n").as_deref(),
        Some("curve25519-sha256")
    );
    assert_eq!(parse_kex_algorithm("debug1: no kex line here\n"), None);
    assert_eq!(parse_kex_algorithm(""), None);
    // Rekeying: most recent algorithm wins
    assert_eq!(
        parse_kex_algorithm(
            "debug1: kex: algorithm: curve25519-sha256\n\
             debug1: kex: algorithm: sntrup761x25519-sha512\n"
        )
        .as_deref(),
        Some("sntrup761x25519-sha512")
    );

    assert!(is_pq_kex("mlkem768x25519-sha256"));
    assert!(is_pq_kex("sntrup761x25519-sha512"));
    assert!(!is_pq_kex("curve25519-sha256"));
    assert!(!is_pq_kex("ecdh-sha2-nistp256"));
    assert!(!is_pq_kex(""));
}

#[test]
fn test_check_reports_pq_kex_on_posix_and_windows() {
    let m = make_machines();

    // 1. POSIX with post-quantum hybrid KEX
    m.host().push_run(done(
        0,
        b"%OS% :OS\n",
        b"debug1: kex: algorithm: sntrup761x25519-sha512\n",
    ));
    m.host().push_run(done(
        0,
        b"{\"system\": \"Linux\", \"arch\": \"x86_64\"}\n",
        b"debug1: kex: algorithm: sntrup761x25519-sha512\n",
    ));
    let res = m.check("linux-pq").unwrap();
    assert_eq!(res.info["os"], "posix");
    assert_eq!(res.info["system"], "Linux");
    assert_eq!(res.kex_algorithm.as_deref(), Some("sntrup761x25519-sha512"));
    assert!(res.pq_kex);
    // Verify -v was passed to ssh
    assert!(m.host().commands()[0].argv.contains(&"-v".to_string()));
    assert!(m.host().commands()[1].argv.contains(&"-v".to_string()));

    // 2. POSIX with classical KEX -> pq_kex is false
    m.host().push_run(done(
        0,
        b"%OS% :OS\n",
        b"debug1: kex: algorithm: curve25519-sha256\n",
    ));
    m.host().push_run(done(
        0,
        b"{\"system\": \"Linux\"}\n",
        b"debug1: kex: algorithm: curve25519-sha256\n",
    ));
    let classical = m.check("linux-old").unwrap();
    assert_eq!(classical.kex_algorithm.as_deref(), Some("curve25519-sha256"));
    assert!(!classical.pq_kex);

    // 3. No kex line in stderr -> None, pq_kex = false
    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    m.host().push_run(done(0, b"{\"system\": \"Linux\"}\n", b""));
    let none = m.check("linux-quiet").unwrap();
    assert_eq!(none.kex_algorithm, None);
    assert!(!none.pq_kex);
}

#[test]
fn test_require_pq_kex_defaults_off_and_passes_kex_option_to_every_ssh_call() {
    let m = make_machines();
    assert!(!m.require_pq_kex("box"));
    assert!(!m.ssh_args("box", false).unwrap().contains(&PQ_KEX_OPTION.to_string()));

    m.set_require_pq_kex("box", true).unwrap();
    assert!(m.require_pq_kex("box"));

    let assert_has_pq = |argv: &[String]| {
        let pos = argv
            .windows(2)
            .position(|w| w[0] == "-o" && w[1] == PQ_KEX_OPTION);
        assert!(pos.is_some(), "missing PQ KEX option in {argv:?}");
    };

    // ssh_args (batch & interactive)
    assert_has_pq(&m.ssh_args("box", false).unwrap());
    assert_has_pq(&m.ssh_args("box", true).unwrap());

    // detect
    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    m.detect("box").unwrap();
    assert_has_pq(&m.host().commands()[0].argv);

    // execute
    m.host().push_run(done(0, b"{\"ok\": true}\n", b""));
    m.execute("box", None, "true", 10).unwrap();
    assert_has_pq(&m.host().commands()[1].argv);

    // check
    m.host().push_run(done(
        0,
        b"%OS% :OS\n",
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));
    m.host().push_run(done(
        0,
        b"{\"system\": \"Linux\"}\n",
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));
    let res = m.check("box").unwrap();
    assert!(res.pq_kex);
    assert_has_pq(&m.host().commands()[2].argv);
    assert_has_pq(&m.host().commands()[3].argv);

    // forward
    m.host().with_state(|s| s.listening_queue.push_back(Some(true)));
    m.forward("box", 11434, None).unwrap();
    let spawn_argv = m.host().with_state(|s| s.spawns[0].0.clone());
    assert_has_pq(&spawn_argv);

    // Turning it back off removes the option
    m.set_require_pq_kex("box", false).unwrap();
    assert!(!m.require_pq_kex("box"));
    assert!(!m.ssh_args("box", false).unwrap().contains(&PQ_KEX_OPTION.to_string()));
    assert_eq!(identifier("box").unwrap().len(), 16);
    assert_eq!(target("box").unwrap(), "box");
}

#[test]
fn test_check_persists_last_check_on_success_and_failure_and_list_shows_it() {
    let m = make_machines();
    m.save("Lab", "user@lab").unwrap();
    m.save("Win", "user@win").unwrap();
    m.save("Down", "user@down").unwrap();

    // Before any check, last_check is None ("never checked in detail").
    assert_eq!(m.last_check("user@lab"), None);

    // 1. POSIX success
    m.host().with_state(|s| s.now_secs = 1_700_000_100);
    m.host().push_run(done(
        0,
        b"%OS% :OS\n",
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));
    m.host().push_run(done(
        0,
        b"{\"system\": \"Linux\"}\n",
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));
    m.check("user@lab").unwrap();
    let lab_check = m.last_check("user@lab").unwrap();
    assert_eq!(
        lab_check,
        LastCheck {
            reachable: true,
            kex_algorithm: Some("mlkem768x25519-sha256".to_string()),
            pq_kex: true,
            error: None,
            checked: 1_700_000_100,
        }
    );

    // 2. Windows success with classical KEX
    m.host().with_state(|s| s.now_secs = 1_700_000_200);
    m.host().push_run(done(
        0,
        b"Windows_NT $env:OS\r\n",
        b"debug1: kex: algorithm: curve25519-sha256\n",
    ));
    m.host().push_run(done(
        0,
        b"{\"os\": \"windows\", \"shell\": \"powershell\", \"python\": \"3.11.9\"}\n",
        b"debug1: kex: algorithm: curve25519-sha256\n",
    ));
    m.check("user@win").unwrap();
    let win_check = m.last_check("user@win").unwrap();
    assert_eq!(
        win_check,
        LastCheck {
            reachable: true,
            kex_algorithm: Some("curve25519-sha256".to_string()),
            pq_kex: false,
            error: None,
            checked: 1_700_000_200,
        }
    );

    // 3. Failure (unreachable)
    m.host().with_state(|s| s.now_secs = 1_700_000_300);
    m.host().push_run(done(
        255,
        b"",
        b"ssh: connect to host user@down port 22: Connection refused",
    ));
    let err = m.check("user@down").unwrap_err();
    assert!(err.is_unreachable());
    let down_check = m.last_check("user@down").unwrap();
    assert!(!down_check.reachable);
    assert_eq!(down_check.kex_algorithm, None);
    assert!(!down_check.pq_kex);
    assert_eq!(down_check.checked, 1_700_000_300);
    assert!(down_check
        .error
        .as_deref()
        .unwrap()
        .contains("refused the SSH connection"));

    // list() returns sorted summaries with last_check populated
    let listed = m.list();
    let names: Vec<&str> = listed.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(names, ["Down", "Lab", "Win"]);
    assert_eq!(listed[0].last_check, Some(down_check));
    assert_eq!(listed[1].last_check, Some(lab_check));
    assert_eq!(listed[2].last_check, Some(win_check));
}

#[test]
fn test_legacy_systems_file_loads_without_last_check_or_port() {
    let m = make_machines();
    m.save("Old Box", "user@old").unwrap();
    m.host().write_raw(
        &m.systems_path(),
        &serde_json::to_vec(&json!({
            "user@old": {
                "os": "posix",
                "require_pq_kex": true,
                "checked": 1_699_000_000
            },
            "user@zero": {
                "os": "posix",
                "port": 0
            }
        }))
        .unwrap(),
    );

    let rec = m.system("user@old").unwrap();
    assert_eq!(rec.os, Some(RemoteOs::Posix));
    assert!(rec.require_pq_kex);
    assert_eq!(rec.checked, Some(1_699_000_000));
    assert_eq!(rec.port, None);
    assert_eq!(rec.last_check, None);
    assert_eq!(m.last_check("user@old"), None);
    assert_eq!(m.port("user@old"), None);
    assert_eq!(m.port("user@zero"), None);

    let listed = m.list();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].target, "user@old");
    assert_eq!(listed[0].port, None);
    assert_eq!(listed[0].checked, Some(1_699_000_000));
    assert_eq!(listed[0].last_check, None);
}

#[test]
fn test_port_validation_ssh_args_every_call_and_alias_without_port() {
    let m = make_machines();

    // Port 0 is rejected; 1 and 65535 are accepted.
    assert!(validate_port(0).is_err());
    assert_eq!(validate_port(1).unwrap(), 1);
    assert_eq!(validate_port(65535).unwrap(), 65535);
    assert!(m.save_with_port("Bad", "user@bad", Some(0)).is_err());
    assert!(!m.labels().contains_key("user@bad"));

    // Save host with custom port; checked must remain None.
    m.save_with_port("Custom", "user@example.com", Some(2222))
        .unwrap();
    assert_eq!(m.port("user@example.com"), Some(2222));
    assert_eq!(m.system("user@example.com").unwrap().checked, None);

    // Save SSH config alias without port.
    m.save_with_port("Alias Box", "my-ssh-alias", None).unwrap();
    assert_eq!(m.port("my-ssh-alias"), None);
    assert!(!m
        .ssh_args("my-ssh-alias", false)
        .unwrap()
        .contains(&"-p".to_string()));

    let assert_has_port = |argv: &[String], want: &str| {
        let pos = argv.windows(2).position(|w| w[0] == "-p" && w[1] == want);
        assert!(pos.is_some(), "missing -p {want} in {argv:?}");
    };

    // ssh_args (batch & interactive)
    assert_has_port(&m.ssh_args("user@example.com", false).unwrap(), "2222");
    assert_has_port(&m.ssh_args("user@example.com", true).unwrap(), "2222");

    // detect
    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    m.detect("user@example.com").unwrap();
    assert_has_port(&m.host().commands()[0].argv, "2222");

    // execute
    m.host().push_run(done(0, b"{\"ok\": true}\n", b""));
    m.execute("user@example.com", None, "true", 10).unwrap();
    assert_has_port(&m.host().commands()[1].argv, "2222");

    // run
    m.host().push_run(done(0, b"{\"ok\": true}\n", b""));
    m.run("user@example.com", "probe", 10, "").unwrap();
    assert_has_port(&m.host().commands()[2].argv, "2222");

    // check
    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    m.host().push_run(done(0, b"{\"system\": \"Linux\"}\n", b""));
    m.check("user@example.com").unwrap();
    assert_has_port(&m.host().commands()[3].argv, "2222");
    assert_has_port(&m.host().commands()[4].argv, "2222");

    // forward
    m.host()
        .with_state(|s| s.listening_queue.push_back(Some(true)));
    m.forward("user@example.com", 11434, None).unwrap();
    let spawn_argv = m.host().with_state(|s| s.spawns[0].0.clone());
    assert_has_port(&spawn_argv, "2222");

    // list() shows the port on the host and None on the alias
    let listed = m.list();
    assert_eq!(listed[0].target, "my-ssh-alias");
    assert_eq!(listed[0].port, None);
    assert_eq!(listed[1].target, "user@example.com");
    assert_eq!(listed[1].port, Some(2222));

    // Clearing the port removes -p
    m.set_port("user@example.com", None).unwrap();
    assert_eq!(m.port("user@example.com"), None);
    assert!(!m
        .ssh_args("user@example.com", false)
        .unwrap()
        .contains(&"-p".to_string()));
}

#[test]
fn test_new_key_uses_eva_label_and_existing_legacy_key_is_preserved() {
    let m = make_machines();
    let id_new = identifier("user@newbox").unwrap();
    let key_new = m.identity("user@newbox").unwrap();
    let pub_new = key_new.with_extension("pub");
    m.host()
        .write_raw(&pub_new, format!("ssh-ed25519 AAAAnew eva-{id_new}\n").as_bytes());
    m.host().push_run(done(0, b"", b""));

    let line_new = m.pairing_line("user@newbox").unwrap();
    assert!(line_new.contains(&format!("eva-{id_new}")));
    let cmds = m.host().commands();
    assert_eq!(cmds.len(), 1);
    let c_pos = cmds[0].argv.iter().position(|a| a == "-C").unwrap();
    assert_eq!(cmds[0].argv[c_pos + 1], format!("eva-{id_new}"));

    // Pre-existing key with legacy agent-workbench-<id> label is kept untouched
    let id_old = identifier("user@legacy").unwrap();
    let key_old = m.identity("user@legacy").unwrap();
    let pub_old = key_old.with_extension("pub");
    let legacy_pub = format!("ssh-ed25519 AAAAold agent-workbench-{id_old}\n");
    m.host().write_raw(&key_old, b"existing-private-key");
    m.host().write_raw(&pub_old, legacy_pub.as_bytes());

    let line_old = m.pairing_line("user@legacy").unwrap();
    // No new ssh-keygen command was run
    assert_eq!(m.host().commands().len(), 1);
    assert!(line_old.contains(&format!("agent-workbench-{id_old}")));
    assert_eq!(m.host().read_file(&key_old).unwrap(), b"existing-private-key");
    assert_eq!(
        m.host().read_file(&pub_old).unwrap(),
        legacy_pub.as_bytes()
    );
}

#[test]
fn test_remove_without_and_with_forwards_leaves_user_ssh_files_alone() {
    let m = make_machines();
    // Pretend the user also has ~/.ssh/config and known_hosts in the fake filesystem.
    let user_ssh_config = PathBuf::from("/home/user/.ssh/config");
    let user_known_hosts = PathBuf::from("/home/user/.ssh/known_hosts");
    m.host().write_raw(&user_ssh_config, b"Host demo\n");
    m.host().write_raw(&user_known_hosts, b"192.0.2.10 ssh-ed25519 AAAA\n");

    // 1) Remove a machine without forwards.
    m.save_with_port("quiet-box", "user@192.0.2.11", Some(2222))
        .unwrap();
    let report = m.remove("user@192.0.2.11").unwrap();
    assert_eq!(report.label, "quiet-box");
    assert_eq!(report.target, "user@192.0.2.11");
    assert_eq!(report.forwards_stopped, 0);
    assert_eq!(report.stale_forwards_removed, 0);
    assert!(m.labels().is_empty());
    assert!(m.system("user@192.0.2.11").is_none());

    // 2) Remove a machine with one live owned forward and one stale forward.
    m.save("gpu-box", "user@192.0.2.10").unwrap();
    let key = m.identity("user@192.0.2.10").unwrap();
    let folder = key.parent().unwrap().to_path_buf();
    m.host().write_raw(&key, b"eva-private-key");
    m.host().write_raw(&key.with_extension("pub"), b"eva-public-key");

    m.host().with_state(|s| {
        s.processes.insert(
            10_001,
            ProcessInfo {
                pid: 10_001,
                name: "ssh".to_string(),
                create_time_secs: 1_700_000_010.0,
                is_zombie: false,
            },
        );
        s.listening_queue.push_back(Some(true));
    });
    let local = m
        .forward_with_local_port("user@192.0.2.10", 11434, None)
        .unwrap();
    assert!(local >= 1024);

    // Add a stale tunnel record whose PID now belongs to another program.
    let stale_path = folder.join("tunnel-8080.json");
    m.host().write_raw(
        &stale_path,
        br#"{"port":42000,"remote":8080,"pid":20002,"born":1700000000.0}"#,
    );
    m.host().with_state(|s| {
        s.processes.insert(
            20_002,
            ProcessInfo {
                pid: 20_002,
                name: "python3".to_string(),
                create_time_secs: 1_700_000_500.0,
                is_zombie: false,
            },
        );
    });

    let report = m.remove("user@192.0.2.10").unwrap();
    assert_eq!(report.forwards_stopped, 1);
    assert_eq!(report.stale_forwards_removed, 1);
    assert!(m.labels().is_empty());
    assert!(m.links().is_empty());
    assert!(!m.host().file_exists(&key));
    assert!(!m.host().file_exists(&key.with_extension("pub")));
    assert!(!m.host().file_exists(&stale_path));
    assert!(!m.host().file_exists(&folder.join("tunnel-11434.json")));

    // Owned SSH PID was ended; unrelated program PID was NOT ended.
    let ended: Vec<u32> = m
        .host()
        .with_state(|s| s.ended_pids.iter().map(|(p, _)| *p).collect());
    assert_eq!(ended, vec![10_001]);

    // User's own SSH files are untouched.
    assert_eq!(m.host().read_file(&user_ssh_config).unwrap(), b"Host demo\n");
    assert_eq!(
        m.host().read_file(&user_known_hosts).unwrap(),
        b"192.0.2.10 ssh-ed25519 AAAA\n"
    );
}

#[test]
fn test_forward_with_local_port_picks_free_and_refuses_taken() {
    let m = make_machines();
    m.save("gpu-box", "user@192.0.2.10").unwrap();
    m.host().with_state(|s| {
        s.busy_ports.push(18080);
        s.processes.insert(
            10_001,
            ProcessInfo {
                pid: 10_001,
                name: "ssh".to_string(),
                create_time_secs: 1_700_000_010.0,
                is_zombie: false,
            },
        );
        s.listening_queue.push_back(Some(true));
    });

    // Taken --local-port is refused without spawning ssh.
    let err = m
        .forward_with_local_port("user@192.0.2.10", 11434, Some(18080))
        .unwrap_err();
    assert!(err.message().contains("18080"));
    assert!(err.message().contains("already in use"));
    assert!(m.host().with_state(|s| s.spawns.is_empty()));

    // Omitting --local-port picks a free port and records the forward + link.
    let chosen = m
        .forward_with_local_port("user@192.0.2.10", 11434, None)
        .unwrap();
    assert_eq!(chosen, 41001);
    assert_eq!(m.open_forward_count("user@192.0.2.10"), 1);
    let links = m.links();
    assert_eq!(links.len(), 1);
    assert_eq!(links.values().next().unwrap().remote_port, 11434);
}

#[test]
fn test_forward_argv_binds_loopback_only_and_carries_no_secrets() {
    let m = make_machines();
    m.save_with_port("gpu-box", "user@192.0.2.10", Some(2222))
        .unwrap();
    m.set_require_pq_kex("user@192.0.2.10", true).unwrap();

    let argv = m.forward_argv("user@192.0.2.10", 11434, 41000).unwrap();
    assert_eq!(argv[0], "ssh");
    assert!(argv.contains(&"-NT".to_string()));
    assert!(argv.contains(&"ExitOnForwardFailure=yes".to_string()));
    assert!(argv.contains(&PQ_KEX_OPTION.to_string()));
    let l_pos = argv.iter().position(|a| a == "-L").unwrap();
    assert_eq!(argv[l_pos + 1], "127.0.0.1:41000:127.0.0.1:11434");
    let p_pos = argv.iter().position(|a| a == "-p").unwrap();
    assert_eq!(argv[p_pos + 1], "2222");
    assert_eq!(argv.last().map(String::as_str), Some("user@192.0.2.10"));
    let joined = argv.join(" ");
    assert!(!joined.contains("BEGIN"));
    assert!(!joined.contains("password"));
    assert!(m.host().with_state(|s| s.spawns.is_empty()));
}

#[test]
fn test_list_forwards_open_count_and_unforward_live_stale_and_reused_pid() {
    let m = make_machines();
    m.save("gpu-box", "user@192.0.2.10").unwrap();
    let folder = m
        .identity("user@192.0.2.10")
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();

    // Live Eva-owned ssh forward on remote port 11434.
    m.host().with_state(|s| {
        s.processes.insert(
            10_001,
            ProcessInfo {
                pid: 10_001,
                name: "ssh".to_string(),
                create_time_secs: 1_700_000_020.0,
                is_zombie: false,
            },
        );
        s.listening_queue.push_back(Some(true));
    });
    let local = m
        .forward_with_local_port("user@192.0.2.10", 11434, None)
        .unwrap();

    // Stale forward record on remote port 8000 whose PID now belongs to another program.
    let reused_pid = 22_222u32;
    m.host().write_raw(
        &folder.join("tunnel-8000.json"),
        format!(
            r#"{{"port":42001,"remote":8000,"pid":{reused_pid},"born":1700000000.0}}"#
        )
        .as_bytes(),
    );
    m.host().with_state(|s| {
        s.processes.insert(
            reused_pid,
            ProcessInfo {
                pid: reused_pid,
                name: "firefox".to_string(),
                create_time_secs: 1_700_000_999.0,
                is_zombie: false,
            },
        );
    });

    let entries = m.list_forwards();
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].remote_port, 8000);
    assert!(!entries[0].running);
    assert_eq!(entries[1].remote_port, 11434);
    assert_eq!(entries[1].local_port, local);
    assert!(entries[1].running);
    assert_eq!(m.open_forward_count("user@192.0.2.10"), 1);

    // Unforward the stale/reused-PID record: removes record, does NOT kill reused_pid.
    let stale_res = m.unforward("user@192.0.2.10", 8000).unwrap();
    assert_eq!(
        stale_res,
        crate::UnforwardOutcome::RemovedStale {
            local_port: Some(42001)
        }
    );
    assert!(!m.host().file_exists(&folder.join("tunnel-8000.json")));
    assert!(m.host().with_state(|s| s.ended_pids.is_empty()));

    // Unforward the live forward: stops PID 10_001 and removes record.
    let live_res = m.unforward("user@192.0.2.10", 11434).unwrap();
    assert_eq!(
        live_res,
        crate::UnforwardOutcome::Stopped {
            local_port: local,
            pid: 10_001
        }
    );
    assert_eq!(m.open_forward_count("user@192.0.2.10"), 0);
    let ended: Vec<u32> = m
        .host()
        .with_state(|s| s.ended_pids.iter().map(|(p, _)| *p).collect());
    assert_eq!(ended, vec![10_001]);

    // Unforwarding again returns NotFound.
    assert_eq!(
        m.unforward("user@192.0.2.10", 11434).unwrap(),
        crate::UnforwardOutcome::NotFound
    );
}

#[test]
fn test_posix_check_uses_sh_c_without_python_or_stdin_and_parses_json() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    m.host().push_run(done(
        0,
        b"%OS% :OS\n",
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));
    m.host().push_run(done(
        0,
        br#"{"system":"Linux","release":"6.12.0","arch":"x86_64","hostname":"demo-box","ram_gib":62.5,"gpu":"Demo GPU","tmux":true,"llama_server":false}
"#,
        b"debug1: kex: algorithm: mlkem768x25519-sha256\n",
    ));

    let res = m.check("user@192.0.2.10").unwrap();
    assert_eq!(res.info["os"], "posix");
    assert_eq!(res.info["system"], "Linux");
    assert_eq!(res.info["release"], "6.12.0");
    assert_eq!(res.info["arch"], "x86_64");
    assert_eq!(res.info["hostname"], "demo-box");
    assert_eq!(res.info["ram_gib"], 62.5);
    assert_eq!(res.info["gpu"], "Demo GPU");
    assert_eq!(res.info["tmux"], true);
    assert_eq!(res.info["llama_server"], false);
    assert_eq!(res.kex_algorithm.as_deref(), Some("mlkem768x25519-sha256"));
    assert!(res.pq_kex);

    let cmds = m.host().commands();
    assert_eq!(cmds.len(), 2);
    assert_eq!(cmds[1].stdin, None);
    let remote = cmds[1].argv.last().unwrap();
    assert_eq!(remote, POSIX_CHECK_CMD);
    assert!(remote.starts_with("sh -c '") && remote.ends_with('\''));
    assert!(
        !remote.to_ascii_lowercase().contains("python"),
        "remote command must not mention python: {remote}"
    );
    // Single remote command argument after the target host.
    let host_idx = cmds[1]
        .argv
        .iter()
        .position(|a| a == "user@192.0.2.10")
        .unwrap();
    assert_eq!(cmds[1].argv.len(), host_idx + 2);
}

#[test]
fn test_posix_check_ignores_banner_lines_before_json() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    m.host().push_run(done(
        0,
        b"Welcome to demo-box\nLast login: Mon Jan  1 00:00:00\n{\"system\":\"Darwin\",\"release\":\"24.3.0\",\"arch\":\"arm64\",\"tmux\":false,\"llama_server\":true}\n",
        b"debug1: kex: algorithm: sntrup761x25519-sha512\n",
    ));

    let res = m.check("user@192.0.2.10").unwrap();
    assert_eq!(res.info["os"], "posix");
    assert_eq!(res.info["system"], "Darwin");
    assert_eq!(res.info["arch"], "arm64");
    assert_eq!(res.info["llama_server"], true);
    assert!(res.pq_kex);
}

#[test]
fn test_posix_check_succeeds_when_optional_tool_fields_are_missing() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    m.host().push_run(done(
        0,
        b"{\"system\":\"Linux\",\"arch\":\"x86_64\",\"tmux\":false,\"llama_server\":false}\n",
        b"",
    ));

    let res = m.check("user@192.0.2.10").unwrap();
    assert_eq!(res.info["os"], "posix");
    assert_eq!(res.info["system"], "Linux");
    assert!(res.info.get("gpu").is_none());
    assert!(res.info.get("ram_gib").is_none());
}

#[test]
fn test_posix_check_empty_reply_says_nothing_came_back() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    for empty_stdout in [b"".as_slice(), b"   \n\t\r\n".as_slice()] {
        m.host().push_run(done(0, b"%OS% :OS\n", b""));
        m.host().push_run(done(0, empty_stdout, b""));
        let err = m.check("user@192.0.2.10").unwrap_err();
        let msg = err.message();
        assert!(msg.contains("Eva"), "msg: {msg}");
        assert!(!msg.contains("Workbench"), "msg: {msg}");
        assert!(msg.contains("nothing came back"), "msg: {msg}");
    }
}

#[test]
fn test_posix_check_unreadable_reply_shows_first_120_sanitized_chars() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    let mut reply = String::from("\x1b[31mBanner:\x07\n");
    reply.push_str(&"x".repeat(150));
    reply.push_str("TAIL_MARKER");
    m.host().push_run(done(0, b"%OS% :OS\n", b""));
    m.host().push_run(done(0, reply.as_bytes(), b""));

    let err = m.check("user@192.0.2.10").unwrap_err();
    let msg = err.message();
    assert!(msg.contains("Eva"), "msg: {msg}");
    assert!(!msg.contains("Workbench"), "msg: {msg}");
    assert!(
        msg.chars().all(|c| !c.is_control()),
        "control char leaked into error message: {msg:?}"
    );
    let preview = msg
        .split_once("Reply started with: ")
        .map(|(_, p)| p)
        .expect("expected reply preview");
    assert_eq!(preview.chars().count(), 120);
    assert!(preview.starts_with("[31mBanner: xxxxx"), "preview: {preview}");
    assert!(!msg.contains("TAIL_MARKER"), "preview exceeded 120 chars: {msg}");
}

#[test]
fn test_windows_check_with_empty_script_says_not_supported_yet() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    m.host()
        .push_run(done(0, b"Windows_NT $env:OS\r\n", b""));

    let err = m.check("user@win-box").unwrap_err();
    assert_eq!(
        err.message(),
        "Checking a Windows computer is not supported yet."
    );
    // Only WIN_DETECT ran; PowerShell was never invoked with an empty script.
    assert_eq!(m.host().commands().len(), 1);
    assert_eq!(m.host().commands()[0].argv.last().unwrap(), WIN_DETECT);
}

#[test]
fn test_run_with_empty_scripts_says_not_part_of_eva_yet() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    let posix_err = m.run("user@192.0.2.10", "probe", 20, "").unwrap_err();
    assert_eq!(
        posix_err.message(),
        "Running remote actions on a machine is not part of Eva yet."
    );
    assert!(m.host().commands().is_empty());

    m.update_system("user@win-box", |r| r.os = Some(RemoteOs::Windows))
        .unwrap();
    let win_err = m.run("user@win-box", "probe", 20, "").unwrap_err();
    assert_eq!(
        win_err.message(),
        "Running remote actions on a machine is not part of Eva yet."
    );
    assert!(m.host().commands().is_empty());
}

#[test]
fn test_no_workbench_message_in_crate_source() {
    let needle = concat!("Work", "bench");
    let src_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut offenders = Vec::new();
    for entry in std::fs::read_dir(&src_dir).expect("read src dir") {
        let path = entry.expect("dir entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("rs") {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let text = std::fs::read_to_string(&path).expect("read source file");
        let mut in_block_comment = false;
        for (idx, raw_line) in text.lines().enumerate() {
            let mut line = raw_line;
            // Strip block comments on this line.
            let mut stripped = String::new();
            while !line.is_empty() {
                if in_block_comment {
                    if let Some((_, rest)) = line.split_once("*/") {
                        in_block_comment = false;
                        line = rest;
                    } else {
                        line = "";
                    }
                } else if let Some((before, rest)) = line.split_once("/*") {
                    stripped.push_str(before);
                    in_block_comment = true;
                    line = rest;
                } else {
                    stripped.push_str(line);
                    line = "";
                }
            }
            // Strip line comments (// ...).
            let code = stripped.split("//").next().unwrap_or("");
            let trimmed = code.trim_start();
            // Allow test function names.
            if trimmed.starts_with("fn test_") {
                continue;
            }
            // Allow negative assertions in tests.rs that verify the old word is absent.
            if file_name == "tests.rs" && code.contains("!msg.contains(") {
                continue;
            }
            if code.contains(needle) {
                offenders.push(format!("{file_name}:{}: {raw_line}", idx + 1));
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "Found '{needle}' in eva-machines source:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn test_parse_macos_ps_line() {
    use crate::host::parse_macos_ps_line;

    // 2026-12-04 11:58:02 UTC == 1_796_385_482.
    let info = parse_macos_ps_line(4242, "Fri Dec  4 11:58:02 2026 Ss   /usr/bin/ssh")
        .expect("parses normal ssh line");
    assert_eq!(info.pid, 4242);
    assert_eq!(info.name, "ssh");
    assert_eq!(info.create_time_secs, 1_796_385_482.0);
    assert!(!info.is_zombie);

    // Zombie process and path with spaces.
    let zombie = parse_macos_ps_line(77, "Thu Jan 16 09:05:00 2025 Z+   /Applications/My App/ssh")
        .expect("parses zombie with spaced path");
    assert_eq!(zombie.name, "ssh");
    assert!(zombie.is_zombie);
    assert_eq!(zombie.create_time_secs, 1_737_018_300.0);

    // Rejects malformed / empty lines.
    assert!(parse_macos_ps_line(1, "").is_none());
    assert!(parse_macos_ps_line(1, "Fri Foo 4 11:58:02 2026 Ss ssh").is_none());
    assert!(parse_macos_ps_line(1, "Fri Dec 4 25:00:00 2026 Ss ssh").is_none());
    assert!(parse_macos_ps_line(1, "Fri Dec 4 11:58:02 2026 Ss").is_none());
}

#[test]
fn test_forward_records_started_at_and_handles_legacy_record() {
    let m = make_machines();
    m.save("server", "user@192.0.2.10").unwrap();
    let fixed_now: u64 = 1_796_385_480;
    m.host().with_state(|s| {
        s.now_secs = fixed_now;
        // Simulate macOS/procfs-absent process where create_time_secs == 0.0.
        s.processes.insert(
            10_001,
            ProcessInfo {
                pid: 10_001,
                name: "ssh".to_string(),
                create_time_secs: 0.0,
                is_zombie: false,
            },
        );
    });

    let local = m.forward_with_local_port("user@192.0.2.10", 8081, None).unwrap();
    assert_eq!(local, 41000);

    // Tunnel file has started_at persisted.
    let folder = m.identity("user@192.0.2.10").unwrap().parent().unwrap().to_path_buf();
    let raw = m.host().read_json(&folder.join("tunnel-8081.json"));
    assert_eq!(raw["started_at"], json!(fixed_now));

    // forwards_for reads started_at back even though born == 0.0.
    let entries = m.forwards_for("user@192.0.2.10");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].born, Some(fixed_now));
    assert!(entries[0].running);

    // Legacy record without started_at and with born == 0.0 yields born: None.
    m.host().write_raw(
        &folder.join("tunnel-8082.json"),
        br#"{"port":41001,"remote":8082,"pid":88888,"born":0.0}"#,
    );
    let entries = m.forwards_for("user@192.0.2.10");
    let legacy = entries.iter().find(|e| e.remote_port == 8082).unwrap();
    assert_eq!(legacy.born, None);
}

#[test]
fn test_forward_closed_remote_port_ends_child_and_cleans_up() {
    let m = make_machines();
    m.save("server", "user@192.0.2.10").unwrap();
    m.host().with_state(|s| s.probe_target_queue.push_back(false));

    let err = m
        .forward_with_local_port("user@192.0.2.10", 8081, None)
        .unwrap_err();
    assert!(
        matches!(
            err,
            crate::MachineError::PortClosed {
                remote_port: 8081,
                ..
            }
        ),
        "unexpected err: {err:?}"
    );
    // Child was ended and no tunnel record or link row remains.
    assert_eq!(m.host().with_state(|s| s.ended_children.clone()), vec![1]);
    let folder = m.identity("user@192.0.2.10").unwrap().parent().unwrap().to_path_buf();
    assert!(!m.host().file_exists(&folder.join("tunnel-8081.json")));
    assert!(!m.host().file_exists(&folder.join("tunnel-8081.log")));
    assert!(m.links().is_empty());
}

#[test]
fn remove_machine_revokes_tagged_ssh_key_and_reports_offline_warning() {
    use crate::{machine_key_tag, posix_revoke_key_command, tag_public_key};

    let m = make_machines();

    // 1) Online host: revokes only Eva's tagged key over SSH, then cleans up local state.
    m.save_with_port("gpu-box", "user@192.0.2.10", Some(2222))
        .unwrap();
    let id = identifier("user@192.0.2.10").unwrap();
    let tag = machine_key_tag(&id);
    assert_eq!(tag, format!("eva-machine:{id}"));

    let tagged_pub = tag_public_key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey old-comment", &id);
    assert_eq!(
        tagged_pub,
        format!("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAITestKey eva-machine:{id}")
    );

    let key = m.identity("user@192.0.2.10").unwrap();
    m.host().write_raw(&key, b"eva-private-key");
    m.host()
        .write_raw(&key.with_extension("pub"), format!("{tagged_pub}\n").as_bytes());
    m.host().push_run(done(0, b"", b""));

    let outcome = m.remove_with_revoke("user@192.0.2.10").unwrap();
    assert!(outcome.removed_locally);
    assert!(outcome.remote_key_revoked);
    assert!(outcome.warning.is_none());
    assert_eq!(outcome.report.target, "user@192.0.2.10");
    assert!(!m.host().file_exists(&key));
    assert!(!m.host().file_exists(&key.with_extension("pub")));
    assert!(m.labels().is_empty());

    let cmds = m.host().commands();
    assert_eq!(cmds.len(), 1);
    let argv = &cmds[0].argv;
    assert_eq!(argv[0], "ssh");
    assert!(argv.windows(2).any(|w| w == ["-p", "2222"]));
    assert!(argv
        .windows(2)
        .any(|w| w[0] == "-i" && w[1] == key.to_string_lossy()));
    let remote_cmd = argv.last().expect("remote revoke command");
    assert!(remote_cmd.contains("mktemp"));
    assert!(remote_cmd.contains("chmod 600"));
    assert!(remote_cmd.contains("mv -f"));
    assert!(remote_cmd.contains("grep -vF"));
    assert!(remote_cmd.contains(&tag));
    assert!(remote_cmd.contains(&tagged_pub));

    let tag_only_cmd = posix_revoke_key_command(None, &id);
    assert!(tag_only_cmd.contains(&tag));
    assert!(tag_only_cmd.contains("chmod 600"));

    // Verify the generated POSIX command removes only the tagged key and preserves other keys.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        use std::process::Command;

        let tmp_home = std::env::temp_dir().join(format!("eva-revoke-test-{}", std::process::id()));
        let ssh_dir = tmp_home.join(".ssh");
        std::fs::create_dir_all(&ssh_dir).unwrap();
        let ak = ssh_dir.join("authorized_keys");
        let other_a = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOtherKeyA user@example.com";
        let other_b = "ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgOtherKeyB admin@example.com";
        std::fs::write(&ak, format!("{other_a}\n{tagged_pub}\n{other_b}\n")).unwrap();

        let script = posix_revoke_key_command(Some(&tagged_pub), &id);
        let status = Command::new("sh")
            .arg("-c")
            .arg(&script)
            .env("HOME", &tmp_home)
            .status()
            .expect("run sh");
        assert!(status.success(), "revoke command failed: {status}");

        let remaining = std::fs::read_to_string(&ak).unwrap();
        assert!(remaining.contains(other_a));
        assert!(remaining.contains(other_b));
        assert!(!remaining.contains(&tagged_pub));
        assert!(!remaining.contains(&tag));
        let mode = std::fs::metadata(&ak).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let _ = std::fs::remove_dir_all(&tmp_home);
    }

    // 2) Offline host: remote revocation fails, local removal succeeds, warning is reported.
    m.save("offline-box", "user@192.0.2.11").unwrap();
    let offline_id = identifier("user@192.0.2.11").unwrap();
    let offline_key = m.identity("user@192.0.2.11").unwrap();
    let offline_pub = tag_public_key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOffline", &offline_id);
    m.host().write_raw(&offline_key, b"offline-private-key");
    m.host().write_raw(
        &offline_key.with_extension("pub"),
        format!("{offline_pub}\n").as_bytes(),
    );
    m.host().push_run(done(
        255,
        b"",
        b"ssh: connect to host 192.0.2.11 port 22: Connection timed out",
    ));

    let offline_outcome = m.remove_with_revoke("user@192.0.2.11").unwrap();
    assert!(offline_outcome.removed_locally);
    assert!(!offline_outcome.remote_key_revoked);
    let warning = offline_outcome
        .warning
        .as_deref()
        .expect("offline warning should be present");
    assert!(warning.contains("user@192.0.2.11"));
    assert!(warning.contains("could not revoke"));
    assert!(!m.host().file_exists(&offline_key));
    assert!(!m.host().file_exists(&offline_key.with_extension("pub")));
    assert!(m.labels().is_empty());
}

#[test]
fn add_computer_never_replaces_existing_or_unreadable_entries() {
    let m = Machines::new(PathBuf::from("/fake-data"), FakeHost::new());
    m.add_new("build", "user@example.com").unwrap();
    m.add_new("portable", "travel").unwrap();
    let before = m.labels();
    assert_eq!(before.len(), 2);
    for (name, host) in [
        ("other", "travel"), ("other", "BUILD"), ("build", "alias"),
        ("-name", "alias"), ("local", "alias"), ("other", "-o option"),
    ] {
        assert!(m.add_new(name, host).is_err());
    }
    assert_eq!(m.labels(), before);
    m.host.write_file_atomic(&m.hosts_path(), b"broken").unwrap();
    assert!(m.add_new("new", "alias").is_err());
    assert_eq!(m.host.read_file(&m.hosts_path()).unwrap(), b"broken");
}
