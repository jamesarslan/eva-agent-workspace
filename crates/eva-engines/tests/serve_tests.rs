#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use eva_catalog::{CancelToken, HttpClient, HttpError, HttpStream};
use eva_engines::{
    build_llama_command, build_llama_env, key_file_path, log_path, parse_linux_proc_stat,
    parse_linux_vm_rss_bytes, read_log_tail, read_record, record_path, server_status,
    server_status_with_keys, start_server, start_server_with_keys, stop_server, CommandOutput,
    EngineError, EngineHost, ProcessIdentity, ServeError, ServeKeyStore, ServeRecord,
    ServeStartOutcome, ServeStartRequest, StaleReason, StopOutcome, System, DEFAULT_SERVE_PORT,
    LLAMA_TARGET, SERVE_VAULT_KEY,
};

struct NoopHttp;
impl HttpClient for NoopHttp {
    fn get(
        &self,
        _url: &str,
        _headers: &[(String, String)],
        _timeout: Duration,
    ) -> Result<HttpStream, HttpError> {
        Err(HttpError::Transport {
            message: "unused in serve tests".to_string(),
        })
    }
}

struct FakeServeHost {
    system: System,
    http: NoopHttp,
    state: Mutex<FakeState>,
}

struct FakeState {
    binary: Option<PathBuf>,
    now_secs: u64,
    port_listening: bool,
    health_after_polls: usize,
    health_polls: usize,
    exit_after_polls: Option<usize>,
    early_log_lines: Vec<String>,
    next_pid: u32,
    processes: HashMap<u32, ProcessIdentity>,
    spawned: Vec<(PathBuf, Vec<String>, Vec<(String, String)>, PathBuf)>,
    terminated: Vec<u32>,
    killed: Vec<u32>,
    kill_on_term: bool,
    last_health_key: Option<String>,
}

impl FakeServeHost {
    fn new(binary: Option<PathBuf>) -> Self {
        Self {
            system: System::Linux,
            http: NoopHttp,
            state: Mutex::new(FakeState {
                binary,
                now_secs: 1_750_000_000,
                port_listening: false,
                health_after_polls: 1,
                health_polls: 0,
                exit_after_polls: None,
                early_log_lines: Vec::new(),
                next_pid: 4200,
                processes: HashMap::new(),
                spawned: Vec::new(),
                terminated: Vec::new(),
                killed: Vec::new(),
                kill_on_term: true,
                last_health_key: None,
            }),
        }
    }
}

impl EngineHost for FakeServeHost {
    fn system(&self) -> System {
        self.system
    }

    fn arch(&self) -> String {
        "x86_64".to_string()
    }

    fn which(&self, _program: &str) -> Option<PathBuf> {
        None
    }

    fn file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn env_var(&self, _key: &str) -> Option<String> {
        None
    }

    fn run_command(
        &self,
        _program: &Path,
        _args: &[&str],
        _env: &[(&str, &str)],
        _timeout: Duration,
    ) -> io::Result<CommandOutput> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unused"))
    }

    fn run_command_cancellable(
        &self,
        _program: &Path,
        _args: &[&str],
        _env: &[(&str, &str)],
        _cancel: Option<&CancelToken>,
    ) -> Result<i32, EngineError> {
        Err(EngineError::Unsupported("unused".to_string()))
    }

    fn linux_find_vulkan_library(&self) -> bool {
        false
    }

    fn windows_display_adapters(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    fn free_space(&self, _path: &Path) -> io::Result<u64> {
        Ok(100_000_000_000)
    }

    fn http_client(&self) -> &dyn HttpClient {
        &self.http
    }

    fn runtime_binary_path(&self, _data_dir: &Path, target: &str, _exe: &str) -> Option<PathBuf> {
        let state = self.state.lock().unwrap();
        if target == LLAMA_TARGET {
            state.binary.clone()
        } else {
            None
        }
    }

    fn now_unix_secs(&self) -> u64 {
        self.state.lock().unwrap().now_secs
    }

    fn port_listening(&self, _port: u16) -> bool {
        self.state.lock().unwrap().port_listening
    }

    fn health_ok(&self, port: u16) -> bool {
        self.health_ok_with_key(port, None)
    }

    fn health_ok_with_key(&self, _port: u16, api_key: Option<&str>) -> bool {
        let mut state = self.state.lock().unwrap();
        state.last_health_key = api_key.map(ToString::to_string);
        state.health_polls += 1;
        if let Some(exit_at) = state.exit_after_polls {
            if state.health_polls >= exit_at {
                state.processes.clear();
                return false;
            }
        }
        state.health_polls >= state.health_after_polls && !state.processes.is_empty()
    }

    fn random_bytes(&self, buf: &mut [u8]) -> Result<(), String> {
        for (idx, b) in buf.iter_mut().enumerate() {
            *b = (idx as u8).wrapping_add(0x11);
        }
        Ok(())
    }

    fn spawn_detached(
        &self,
        program: &Path,
        args: &[String],
        env: &[(String, String)],
        log_path: &Path,
    ) -> io::Result<u32> {
        let mut state = self.state.lock().unwrap();
        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let log_body = if state.early_log_lines.is_empty() {
            "llama-server: listening on 127.0.0.1\n".to_string()
        } else {
            format!("{}\n", state.early_log_lines.join("\n"))
        };
        fs::write(log_path, log_body)?;

        let pid = state.next_pid;
        state.next_pid += 1;
        state.spawned.push((
            program.to_path_buf(),
            args.to_vec(),
            env.to_vec(),
            log_path.to_path_buf(),
        ));
        state.processes.insert(
            pid,
            ProcessIdentity {
                pid,
                start_id: "987654321".to_string(),
                program: program.display().to_string(),
                rss_bytes: Some(256 * 1024 * 1024),
            },
        );
        Ok(pid)
    }

    fn process_identity(&self, pid: u32) -> Option<ProcessIdentity> {
        self.state.lock().unwrap().processes.get(&pid).cloned()
    }

    fn terminate_process(&self, pid: u32) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        state.terminated.push(pid);
        if self.system == System::Windows && !state.kill_on_term {
            return Err(io::Error::other("no window"));
        }
        if state.kill_on_term {
            state.processes.remove(&pid);
        }
        Ok(())
    }

    fn kill_process(&self, pid: u32) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        state.killed.push(pid);
        state.processes.remove(&pid);
        Ok(())
    }

    fn sleep(&self, _duration: Duration, _cancel: Option<&CancelToken>) {
        // Advance the fake clock by 2 seconds per poll so progress callbacks fire fast.
        self.state.lock().unwrap().now_secs += 2;
    }
}

fn sample_request(dry_run: bool) -> ServeStartRequest {
    ServeStartRequest {
        model_id: "demo-model-q4".to_string(),
        model_path: PathBuf::from("/tmp/models/demo/demo.gguf"),
        context: 16384,
        port: DEFAULT_SERVE_PORT,
        extra_args: vec![],
        dry_run,
        ready_timeout_secs: 120,
        no_key: false,
    }
}

#[test]
fn build_command_binds_loopback_and_passes_options() {
    let cmd = build_llama_command(
        Path::new("/home/user/.eva/runtime/llama-native-b12633/llama-server"),
        Path::new("/home/user/.eva/models/demo/model.gguf"),
        "demo-model",
        32768,
        10532,
        Some(Path::new("/home/user/.eva/run/serve-key")),
        &["-ctk".to_string(), "q8_0".to_string()],
    );
    assert_eq!(cmd[0], "/home/user/.eva/runtime/llama-native-b12633/llama-server");
    assert!(cmd.windows(2).any(|w| w == ["--host", "127.0.0.1"]));
    assert!(cmd.windows(2).any(|w| w == ["--port", "10532"]));
    assert!(cmd.windows(2).any(|w| w == ["-c", "32768"]));
    assert!(cmd.windows(2).any(|w| w == ["--alias", "demo-model"]));
    assert!(cmd
        .windows(2)
        .any(|w| w == ["--api-key-file", "/home/user/.eva/run/serve-key"]));
    assert!(cmd.windows(2).any(|w| w == ["-ctk", "q8_0"]));
    let host = FakeServeHost::new(None);
    let env = build_llama_env(
        &host,
        Path::new("/home/user/.eva/runtime/llama-native-b12633/llama-server"),
    );
    assert_eq!(
        env,
        vec![(
            "LD_LIBRARY_PATH".to_string(),
            "/home/user/.eva/runtime/llama-native-b12633".to_string()
        )]
    );
}

#[test]
fn parses_linux_proc_stat_with_parens_and_vm_rss() {
    let stat = "12345 (llama (server)) S 1 12345 12345 0 -1 4194304 100 0 0 0 10 5 0 0 20 0 4 0 55443322 100000 500";
    let parsed = parse_linux_proc_stat(stat).expect("valid stat");
    assert_eq!(parsed, ('S', "55443322".to_string()));

    let status = "Name:\tllama-server\nVmPeak:\t512000 kB\nVmRSS:\t131072 kB\nThreads:\t8\n";
    assert_eq!(parse_linux_vm_rss_bytes(status), Some(131_072 * 1024));
}

#[test]
fn dry_run_prints_plan_and_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));
    let mut progress_calls = 0usize;

    let outcome = start_server(&host, dir.path(), &sample_request(true), &mut |_, _| {
        progress_calls += 1;
    })
    .expect("dry run succeeds");

    match outcome {
        ServeStartOutcome::DryRun {
            port,
            model_id,
            context,
            command,
            ..
        } => {
            assert_eq!(port, DEFAULT_SERVE_PORT);
            assert_eq!(model_id, "demo-model-q4");
            assert_eq!(context, 16384);
            assert_eq!(command[0], "/fake/bin/llama-server");
        }
        other => panic!("expected DryRun, got {other:?}"),
    }
    assert_eq!(progress_calls, 0);
    assert!(host.state.lock().unwrap().spawned.is_empty());
    assert!(!record_path(dir.path()).exists());
}

#[test]
fn missing_engine_returns_engine_missing() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(None);
    let err = start_server(&host, dir.path(), &sample_request(false), &mut |_, _| {})
        .expect_err("must fail without engine");
    assert_eq!(err, ServeError::EngineMissing);
}

#[test]
fn port_in_use_refuses_without_spawning() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));
    host.state.lock().unwrap().port_listening = true;

    let err = start_server(&host, dir.path(), &sample_request(false), &mut |_, _| {})
        .expect_err("must fail when port is listening");
    assert_eq!(
        err,
        ServeError::PortInUse {
            port: DEFAULT_SERVE_PORT
        }
    );
    assert!(host.state.lock().unwrap().spawned.is_empty());
}

#[test]
fn start_status_logs_and_stop_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));
    host.state.lock().unwrap().health_after_polls = 4;

    let mut progress_updates = Vec::new();
    let outcome = start_server(&host, dir.path(), &sample_request(false), &mut |e, t| {
        progress_updates.push((e, t));
    })
    .expect("server starts");

    let record = match outcome {
        ServeStartOutcome::Started { address, record } => {
            assert_eq!(address, format!("http://127.0.0.1:{DEFAULT_SERVE_PORT}"));
            record
        }
        other => panic!("expected Started, got {other:?}"),
    };
    assert!(!progress_updates.is_empty(), "expected readiness progress updates");
    assert!(record_path(dir.path()).is_file());
    assert_eq!(read_record(dir.path()).unwrap(), Some(record.clone()));

    let status = server_status(&host, dir.path()).expect("status");
    assert!(status.running);
    assert!(!status.stale);
    assert!(status.healthy);
    assert_eq!(status.pid, Some(record.pid));
    assert_eq!(status.rss_bytes, Some(256 * 1024 * 1024));

    let tail = read_log_tail(dir.path(), 10).expect("log tail");
    assert!(tail.exists);
    assert!(!tail.lines.is_empty());

    let stop = stop_server(&host, dir.path()).expect("stop");
    assert!(matches!(stop, StopOutcome::Stopped { .. }));
    assert_eq!(host.state.lock().unwrap().terminated, vec![record.pid]);
    assert!(!record_path(dir.path()).exists());

    let after = server_status(&host, dir.path()).expect("status after stop");
    assert!(!after.running);
    assert!(!after.stale);
}

#[test]
fn early_exit_removes_record_and_returns_log_tail() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));
    {
        let mut st = host.state.lock().unwrap();
        st.health_after_polls = 100;
        st.exit_after_polls = Some(2);
        st.early_log_lines = vec![
            "loading model...".to_string(),
            "error: failed to allocate KV cache".to_string(),
        ];
    }

    let err = start_server(&host, dir.path(), &sample_request(false), &mut |_, _| {})
        .expect_err("must fail on early exit");

    match err {
        ServeError::ExitedEarly { log_tail, .. } => {
            assert!(log_tail.iter().any(|l| l.contains("failed to allocate KV cache")));
        }
        other => panic!("expected ExitedEarly, got {other:?}"),
    }
    assert!(!record_path(dir.path()).exists());
}

#[test]
fn stop_never_kills_reused_pid_and_removes_stale_record() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));

    // Write a stale record for PID 7777 that originally belonged to llama-server at start_id 111.
    let stale = ServeRecord {
        pid: 7777,
        process_start_id: "111".to_string(),
        process_program: "/fake/bin/llama-server".to_string(),
        started_at: 1_750_000_000,
        port: DEFAULT_SERVE_PORT,
        model_id: "demo-model-q4".to_string(),
        model_path: "/tmp/models/demo/demo.gguf".to_string(),
        context: 16384,
        command: vec!["/fake/bin/llama-server".to_string()],
        log_path: log_path(dir.path()).display().to_string(),
        key_required: false,
        key_file: None,
        vault_key: None,
    };
    fs::create_dir_all(record_path(dir.path()).parent().unwrap()).unwrap();
    fs::write(
        record_path(dir.path()),
        serde_json::to_string_pretty(&stale).unwrap(),
    )
    .unwrap();

    // PID 7777 now belongs to an unrelated program with a different start_id.
    host.state.lock().unwrap().processes.insert(
        7777,
        ProcessIdentity {
            pid: 7777,
            start_id: "999".to_string(),
            program: "/usr/bin/sleep".to_string(),
            rss_bytes: Some(4096),
        },
    );

    let status = server_status(&host, dir.path()).expect("status");
    assert!(!status.running);
    assert!(status.stale);

    let outcome = stop_server(&host, dir.path()).expect("stop stale");
    assert_eq!(
        outcome,
        StopOutcome::StaleRemoved {
            record: stale,
            reason: StaleReason::DifferentProcess,
        }
    );
    assert!(host.state.lock().unwrap().terminated.is_empty());
    assert!(host.state.lock().unwrap().killed.is_empty());
    assert!(!record_path(dir.path()).exists());
}

#[derive(Default)]
struct FakeKeyStore {
    entries: Mutex<HashMap<String, String>>,
}

impl ServeKeyStore for FakeKeyStore {
    fn get_key(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.entries.lock().unwrap().get(name).cloned())
    }
    fn set_key(&self, name: &str, value: &str) -> Result<(), String> {
        self.entries
            .lock()
            .unwrap()
            .insert(name.to_string(), value.to_string());
        Ok(())
    }
}

#[test]
fn stop_handles_a_windows_server_without_a_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));
    host.system = System::Windows;
    host.state.lock().unwrap().kill_on_term = false;
    let started = start_server(&host, dir.path(), &sample_request(false), &mut |_, _| {}).unwrap();
    let ServeStartOutcome::Started { record, .. } = started else { panic!("did not start") };
    let stale = eva_engines::serve::ReviewedServer {
        pid: record.pid, model_id: record.model_id.clone(), started_at: record.started_at + 1,
    };
    assert!(eva_engines::serve::stop_reviewed_server(&host, dir.path(), Some(&stale)).is_err());
    assert!(host.state.lock().unwrap().terminated.is_empty());
    assert!(matches!(stop_server(&host, dir.path()), Ok(StopOutcome::Stopped { .. })));
    let state = host.state.lock().unwrap();
    assert_eq!(state.terminated, [record.pid]);
    assert_eq!(state.killed, [record.pid]);
    assert!(state.processes.is_empty());
}

#[test]
fn start_generates_key_stores_in_vault_writes_owner_only_file_and_cleans_on_stop() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));
    let store = FakeKeyStore::default();

    let outcome =
        start_server_with_keys(&host, dir.path(), &sample_request(false), Some(&store), &mut |_, _| {})
            .expect("server starts");
    let record = match outcome {
        ServeStartOutcome::Started { record, .. } => record,
        other => panic!("expected Started, got {other:?}"),
    };

    assert!(record.key_required);
    assert_eq!(record.vault_key.as_deref(), Some(SERVE_VAULT_KEY));
    let kf = key_file_path(dir.path());
    assert!(kf.is_file(), "key file should exist while running");
    let stored_key = store
        .get_key(SERVE_VAULT_KEY)
        .unwrap()
        .expect("key stored in vault");
    assert_eq!(stored_key.len(), 64, "32 random bytes -> 64 hex chars");
    assert_eq!(fs::read_to_string(&kf).unwrap(), stored_key);
    let resolve = |base: &str, model: &str| {
        eva_engines::serve::managed_model_key(&host, dir.path(), base, model)
    };
    let base = format!("{}/v1", record.address());
    assert_eq!(resolve(&base, &record.model_id), Some(stored_key.clone()));
    assert!(resolve(&base, "different-model").is_none());
    assert!(resolve("https://example.com/v1", &record.model_id).is_none());
    assert!(resolve(&format!("{base}/other"), &record.model_id).is_none());

    // Key must NEVER appear in command argv; only --api-key-file <path>.
    assert!(record
        .command
        .windows(2)
        .any(|w| w == ["--api-key-file", &kf.display().to_string()]));
    assert!(!record.command.iter().any(|a| a.contains(&stored_key)));
    assert_eq!(
        host.state.lock().unwrap().last_health_key.as_deref(),
        Some(stored_key.as_str())
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&kf).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "key file must be owner-only (0600)");
    }

    let status = server_status_with_keys(&host, dir.path(), Some(&store)).unwrap();
    assert!(status.running);
    assert!(status.healthy);
    assert!(status.key_required);

    stop_server(&host, dir.path()).unwrap();
    assert!(!kf.exists(), "key file must be removed after stop");
    assert!(resolve(&base, &record.model_id).is_none());
}

#[test]
fn no_key_omits_key_file_and_legacy_record_deserializes_with_key_required_false() {
    let dir = tempfile::tempdir().unwrap();
    let host = FakeServeHost::new(Some(PathBuf::from("/fake/bin/llama-server")));
    let store = FakeKeyStore::default();

    let mut req = sample_request(false);
    req.no_key = true;
    let outcome =
        start_server_with_keys(&host, dir.path(), &req, Some(&store), &mut |_, _| {})
            .expect("no-key server starts");
    let record = match outcome {
        ServeStartOutcome::Started { record, .. } => record,
        other => panic!("expected Started, got {other:?}"),
    };
    assert!(!record.key_required);
    assert!(record.key_file.is_none());
    assert!(record.vault_key.is_none());
    assert!(!record.command.iter().any(|a| a == "--api-key-file"));
    assert!(!key_file_path(dir.path()).exists());
    assert!(store.get_key(SERVE_VAULT_KEY).unwrap().is_none());

    // Legacy serve.json without key_required / key_file / vault_key fields.
    let legacy_json = r#"{
        "pid": 4200,
        "process_start_id": "987654321",
        "process_program": "/fake/bin/llama-server",
        "started_at": 1750000000,
        "port": 10532,
        "model_id": "demo-model-q4",
        "model_path": "/tmp/models/demo/demo.gguf",
        "context": 16384,
        "command": ["/fake/bin/llama-server"],
        "log_path": "/tmp/serve.log"
    }"#;
    fs::write(record_path(dir.path()), legacy_json).unwrap();
    let status = server_status_with_keys(&host, dir.path(), Some(&store)).unwrap();
    assert!(status.running);
    assert!(status.healthy);
    assert!(!status.key_required);
}
