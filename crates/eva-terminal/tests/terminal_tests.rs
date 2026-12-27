#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eva_terminal::{
    constant_time_eq, resolve_cwd_with_probe, resolve_shell_with_probe, sanitize_env,
    validate_shell_name, ClientFrame, Clock, CreateSessionRequest, EnvProbe, NativePtyBackend,
    PtyBackend, PtyEvent, PtyProcess, PtySignal, PtySize, PtySpawnSpec, PtySubscription,
    QuickCommand, ServerFrame, TerminalAuditEvent, TerminalAuditKind, TerminalAuditSink,
    TerminalConfig, TerminalError, TerminalManager, Utf8StreamDecoder, OUTPUT_CHANNEL_CAPACITY,
};
use tempfile::TempDir;
use tokio::sync::broadcast;

// ---------------------------------------------------------------------------------------------
// Deterministic fakes for Clock, EnvProbe, AuditSink, and PtyBackend
// ---------------------------------------------------------------------------------------------

struct FakeClock {
    base: Instant,
    offset_ms: AtomicU64,
    unix_base_ms: u64,
}

impl FakeClock {
    fn new() -> Self {
        Self {
            base: Instant::now(),
            offset_ms: AtomicU64::new(0),
            unix_base_ms: 1_750_000_000_000,
        }
    }

    fn advance(&self, delta: Duration) {
        self.offset_ms
            .fetch_add(delta.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        self.base + Duration::from_millis(self.offset_ms.load(Ordering::SeqCst))
    }

    fn now_unix_ms(&self) -> u64 {
        self.unix_base_ms + self.offset_ms.load(Ordering::SeqCst)
    }
}

#[derive(Default)]
struct FakeEnvProbe {
    vars: HashMap<String, String>,
    executables: HashSet<PathBuf>,
    path_bins: HashMap<String, PathBuf>,
    home: Option<PathBuf>,
    cwd: Option<PathBuf>,
    exe_dir: Option<PathBuf>,
}

impl EnvProbe for FakeEnvProbe {
    fn env_var(&self, name: &str) -> Option<String> {
        self.vars.get(name).cloned()
    }

    fn is_executable_file(&self, path: &Path) -> bool {
        self.executables.contains(path)
    }

    fn find_in_path(&self, binary: &str) -> Option<PathBuf> {
        self.path_bins.get(binary).cloned()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.home.clone()
    }

    fn current_dir(&self) -> Option<PathBuf> {
        self.cwd.clone()
    }

    fn current_exe_dir(&self) -> Option<PathBuf> {
        self.exe_dir.clone()
    }
}

#[derive(Default)]
struct RecordingAuditSink {
    events: Mutex<Vec<TerminalAuditEvent>>,
}

impl RecordingAuditSink {
    fn snapshot(&self) -> Vec<TerminalAuditEvent> {
        self.events.lock().unwrap().clone()
    }
}

impl TerminalAuditSink for RecordingAuditSink {
    fn record(&self, event: TerminalAuditEvent) {
        self.events.lock().unwrap().push(event);
    }
}

struct FakePtyState {
    spec: PtySpawnSpec,
    writes: Vec<Vec<u8>>,
    resizes: Vec<PtySize>,
    signals: Vec<PtySignal>,
    backlog: Vec<u8>,
    attached: bool,
    exit_code: Option<i32>,
    terminated: bool,
}

struct FakePtyHandle {
    state: Arc<Mutex<FakePtyState>>,
    tx: broadcast::Sender<PtyEvent>,
}

impl FakePtyHandle {
    fn push_output(&self, bytes: &[u8]) {
        let mut st = self.state.lock().unwrap();
        if st.attached {
            let _ = self.tx.send(PtyEvent::Output(bytes.to_vec()));
        } else {
            st.backlog.extend_from_slice(bytes);
        }
    }

    fn finish_with_code(&self, code: i32) {
        let mut st = self.state.lock().unwrap();
        st.exit_code = Some(code);
        let _ = self.tx.send(PtyEvent::Exit(code));
    }

    fn spec(&self) -> PtySpawnSpec {
        self.state.lock().unwrap().spec.clone()
    }

    fn writes(&self) -> Vec<Vec<u8>> {
        self.state.lock().unwrap().writes.clone()
    }

    fn resizes(&self) -> Vec<PtySize> {
        self.state.lock().unwrap().resizes.clone()
    }

    fn signals(&self) -> Vec<PtySignal> {
        self.state.lock().unwrap().signals.clone()
    }

    fn is_terminated(&self) -> bool {
        self.state.lock().unwrap().terminated
    }
}

struct FakePtyProcess {
    state: Arc<Mutex<FakePtyState>>,
    tx: broadcast::Sender<PtyEvent>,
    echo_input: Arc<AtomicBool>,
}

impl Drop for FakePtyProcess {
    fn drop(&mut self) {
        let _ = self.terminate();
    }
}

impl PtyProcess for FakePtyProcess {
    fn write_input(&self, data: &[u8]) -> Result<(), TerminalError> {
        let mut st = self.state.lock().unwrap();
        if st.terminated {
            return Err(TerminalError::SessionClosed);
        }
        st.writes.push(data.to_vec());
        let echo = self.echo_input.load(Ordering::SeqCst);
        let attached = st.attached;
        if echo {
            if attached {
                let _ = self.tx.send(PtyEvent::Output(data.to_vec()));
            } else {
                st.backlog.extend_from_slice(data);
            }
        }
        Ok(())
    }

    fn resize(&self, size: PtySize) -> Result<(), TerminalError> {
        let size = PtySize::validated(size.cols, size.rows)?;
        let mut st = self.state.lock().unwrap();
        if st.terminated {
            return Err(TerminalError::SessionClosed);
        }
        st.resizes.push(size);
        Ok(())
    }

    fn send_signal(&self, signal: PtySignal) -> Result<(), TerminalError> {
        let mut st = self.state.lock().unwrap();
        if st.terminated {
            return Err(TerminalError::SessionClosed);
        }
        st.signals.push(signal);
        if matches!(signal, PtySignal::SigTerm | PtySignal::SigKill | PtySignal::SigHup) {
            st.terminated = true;
            st.exit_code = Some(130);
            let _ = self.tx.send(PtyEvent::Exit(130));
        }
        Ok(())
    }

    fn attach(&self) -> PtySubscription {
        let mut st = self.state.lock().unwrap();
        let receiver = self.tx.subscribe();
        st.attached = true;
        let initial_output = std::mem::take(&mut st.backlog);
        let exit_code = st.exit_code;
        PtySubscription {
            initial_output,
            exit_code,
            receiver,
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<PtyEvent> {
        self.tx.subscribe()
    }

    fn exit_code(&self) -> Option<i32> {
        self.state.lock().unwrap().exit_code
    }

    fn terminate(&self) -> Result<(), TerminalError> {
        let mut st = self.state.lock().unwrap();
        st.terminated = true;
        Ok(())
    }
}

struct FakePtyBackend {
    spawned: Mutex<Vec<Arc<FakePtyHandle>>>,
    initial_banner: Mutex<Vec<u8>>,
    echo_input: AtomicBool,
    fail_next: Mutex<Option<TerminalError>>,
}

impl FakePtyBackend {
    fn new() -> Self {
        Self {
            spawned: Mutex::new(Vec::new()),
            initial_banner: Mutex::new(b"welcome$ ".to_vec()),
            echo_input: AtomicBool::new(true),
            fail_next: Mutex::new(None),
        }
    }

    fn fail_next(&self, err: TerminalError) {
        *self.fail_next.lock().unwrap() = Some(err);
    }

    fn spawned(&self) -> Vec<Arc<FakePtyHandle>> {
        self.spawned.lock().unwrap().clone()
    }
}

impl PtyBackend for FakePtyBackend {
    fn spawn(&self, spec: &PtySpawnSpec) -> Result<Box<dyn PtyProcess>, TerminalError> {
        if let Some(err) = self.fail_next.lock().unwrap().take() {
            return Err(err);
        }
        let (tx, _) = broadcast::channel(OUTPUT_CHANNEL_CAPACITY);
        let banner = self.initial_banner.lock().unwrap().clone();
        let state = Arc::new(Mutex::new(FakePtyState {
            spec: spec.clone(),
            writes: Vec::new(),
            resizes: Vec::new(),
            signals: Vec::new(),
            backlog: banner,
            attached: false,
            exit_code: None,
            terminated: false,
        }));
        let echo = Arc::new(AtomicBool::new(self.echo_input.load(Ordering::SeqCst)));
        let handle = Arc::new(FakePtyHandle {
            state: Arc::clone(&state),
            tx: tx.clone(),
        });
        self.spawned.lock().unwrap().push(handle);
        Ok(Box::new(FakePtyProcess {
            state,
            tx,
            echo_input: echo,
        }))
    }
}

fn test_harness(
    config: TerminalConfig,
) -> (
    TerminalManager,
    Arc<FakePtyBackend>,
    Arc<FakeClock>,
    Arc<RecordingAuditSink>,
) {
    let backend = Arc::new(FakePtyBackend::new());
    let clock = Arc::new(FakeClock::new());
    let audit = Arc::new(RecordingAuditSink::default());
    let mut probe = FakeEnvProbe::default();
    probe
        .vars
        .insert("SHELL".into(), "/bin/bash".into());
    probe.executables.insert(PathBuf::from("/bin/bash"));
    probe
        .path_bins
        .insert("pwsh.exe".into(), PathBuf::from("pwsh.exe"));
    let manager = TerminalManager::with_dependencies(
        config,
        backend.clone(),
        clock.clone(),
        Arc::new(probe),
        audit.clone(),
    );
    (manager, backend, clock, audit)
}

// ---------------------------------------------------------------------------------------------
// Core session manager & security tests (Fake PTY)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn create_attach_stream_resize_signal_and_close_flow() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        ..TerminalConfig::default()
    };
    let (mgr, backend, _clock, audit) = test_harness(cfg);

    let created = mgr
        .create_session(CreateSessionRequest {
            actor: Some("user@example.com".into()),
            cols: Some(100),
            rows: Some(32),
            ..Default::default()
        })
        .expect("create session");

    assert_eq!(created.session_id.len(), 32);
    assert!(created
        .session_id
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_eq!(created.ws_ticket.len(), 64);
    assert!(created
        .ws_ticket
        .chars()
        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
    assert_eq!(created.ticket_expires_in_secs, 15);
    assert_eq!(created.cols, 100);
    assert_eq!(created.rows, 32);
    assert_eq!(created.command, "shell");

    // Wrong ticket is rejected without consuming the valid ticket.
    let err = mgr
        .consume_ticket(&created.session_id, "0".repeat(64).as_str())
        .err()
        .expect("wrong ticket must fail");
    assert_eq!(err, TerminalError::InvalidTicket);
    assert_eq!(err.http_status_code(), 401);

    // Valid ticket attaches once, delivering pre-attach backlog and live stream.
    let mut attached = mgr
        .consume_ticket(&created.session_id, &created.ws_ticket)
        .expect("valid ticket must attach");
    assert_eq!(attached.initial_output, b"welcome$ ");
    assert_eq!(
        attached.ready_frame(),
        ServerFrame::Ready {
            session_id: created.session_id.clone(),
            cols: 100,
            rows: 32,
            shell: created.shell.clone(),
            cwd: created.cwd.to_string_lossy().into_owned(),
        }
    );

    // Reusing the exact same ticket fails with TicketAlreadyUsed.
    let reuse = mgr
        .consume_ticket(&created.session_id, &created.ws_ticket)
        .err()
        .expect("second consume must fail");
    assert_eq!(reuse, TerminalError::TicketAlreadyUsed);
    assert_eq!(reuse.http_status_code(), 409);

    // Live input -> echoed output stream.
    mgr.write_input(&created.session_id, b"echo hi\n")
        .expect("write input");
    let event = attached.events.recv().await.expect("receive output");
    assert_eq!(event, PtyEvent::Output(b"echo hi\n".to_vec()));

    // Resize updates both PTY and session summary.
    mgr.resize(&created.session_id, 132, 40).expect("resize");
    assert_eq!(
        mgr.resize(&created.session_id, 0, 40),
        Err(TerminalError::InvalidDimensions { cols: 0, rows: 40 })
    );
    let summary = mgr.list_sessions();
    assert_eq!(summary.len(), 1);
    assert_eq!(summary[0].cols, 132);
    assert_eq!(summary[0].rows, 40);
    assert!(summary[0].attached);
    assert_eq!(summary[0].actor, "user@example.com");

    // Signals are forwarded cleanly.
    mgr.send_signal(&created.session_id, PtySignal::SigInt)
        .expect("send SIGINT");
    let fake_handle = backend.spawned().pop().unwrap();
    assert_eq!(fake_handle.writes(), vec![b"echo hi\n".to_vec()]);
    assert_eq!(
        fake_handle.resizes(),
        vec![PtySize {
            cols: 132,
            rows: 40
        }]
    );
    assert_eq!(fake_handle.signals(), vec![PtySignal::SigInt]);

    // Simulated child output + exit flows over the stream.
    fake_handle.push_output(b"done\n");
    fake_handle.finish_with_code(0);
    assert_eq!(
        attached.events.recv().await.unwrap(),
        PtyEvent::Output(b"done\n".to_vec())
    );
    assert_eq!(attached.events.recv().await.unwrap(), PtyEvent::Exit(0));

    // Close terminates the PTY and removes it from list_sessions.
    mgr.close_session(&created.session_id)
        .expect("close session");
    assert!(fake_handle.is_terminated());
    assert!(mgr.list_sessions().is_empty());

    // Audit log captured Opened -> Rejected (bad ticket) -> Attached -> Rejected (reuse) -> Closed.
    let kinds: Vec<TerminalAuditKind> = audit.snapshot().into_iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            TerminalAuditKind::Opened,
            TerminalAuditKind::Rejected,
            TerminalAuditKind::Attached,
            TerminalAuditKind::Rejected,
            TerminalAuditKind::Closed,
        ]
    );
}

#[test]
fn ticket_expiry_rejects_attach_and_terminates_unattached_session() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        ticket_ttl_secs: 15,
        ..TerminalConfig::default()
    };
    let (mgr, backend, clock, audit) = test_harness(cfg);

    let created = mgr
        .create_session(CreateSessionRequest::default())
        .expect("create session");
    let handle = backend.spawned().pop().unwrap();

    // Advance past the 15-second TTL.
    clock.advance(Duration::from_secs(16));

    let err = mgr
        .consume_ticket(&created.session_id, &created.ws_ticket)
        .err()
        .expect("expired ticket must be rejected");
    assert_eq!(err, TerminalError::TicketExpired);
    assert!(handle.is_terminated());
    assert!(mgr.list_sessions().is_empty());

    let events = audit.snapshot();
    assert_eq!(events.last().unwrap().kind, TerminalAuditKind::Expired);
    assert_eq!(events.last().unwrap().action_name(), "terminal_expired");
}

#[test]
fn max_sessions_cap_enforced_and_reaping_expired_tickets_frees_capacity() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        max_sessions: 2,
        ticket_ttl_secs: 15,
        ..TerminalConfig::default()
    };
    let (mgr, backend, clock, audit) = test_harness(cfg);

    let s1 = mgr
        .create_session(CreateSessionRequest::default())
        .expect("session 1");
    let _a1 = mgr
        .consume_ticket(&s1.session_id, &s1.ws_ticket)
        .expect("attach 1");

    let s2 = mgr
        .create_session(CreateSessionRequest::default())
        .expect("session 2 (unattached)");

    // 3rd session hits cap immediately without spawning a 3rd PTY.
    let err = mgr
        .create_session(CreateSessionRequest::default())
        .unwrap_err();
    assert_eq!(err, TerminalError::MaxSessionsReached { limit: 2 });
    assert_eq!(err.http_status_code(), 429);
    assert_eq!(backend.spawned().len(), 2);

    // Advance 16s so unattached s2's ticket expires; creating s3 automatically reaps s2 and succeeds!
    clock.advance(Duration::from_secs(16));
    let s3 = mgr
        .create_session(CreateSessionRequest::default())
        .expect("session 3 succeeds after s2 expires");
    assert_ne!(s3.session_id, s2.session_id);
    assert_eq!(mgr.list_sessions().len(), 2);
    assert!(backend.spawned()[1].is_terminated());

    let events = audit.snapshot();
    assert!(events
        .iter()
        .any(|e| e.kind == TerminalAuditKind::Expired
            && e.session_id.as_deref() == Some(&s2.session_id)));
}

#[test]
fn disabled_terminal_refuses_create_and_attach() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        enabled: false,
        default_cwd: Some(dir.path().to_path_buf()),
        ..TerminalConfig::default()
    };
    let (mgr, backend, _clock, audit) = test_harness(cfg);

    assert_eq!(
        mgr.create_session(CreateSessionRequest::default()),
        Err(TerminalError::Disabled)
    );
    assert_eq!(
        mgr.consume_ticket("any", "ticket").err(),
        Some(TerminalError::Disabled)
    );
    assert!(backend.spawned().is_empty());
    // Only the refused create is recorded; the attach named no real session.
    assert_eq!(audit.snapshot().len(), 1);
    assert!(audit
        .snapshot()
        .iter()
        .all(|e| e.kind == TerminalAuditKind::Rejected && e.session_id.is_none()));
}

#[test]
fn unknown_session_id_is_refused_without_an_audit_row() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        ..TerminalConfig::default()
    };
    let (mgr, _backend, _clock, audit) = test_harness(cfg);

    let made_up = "session=forged detail=\"injected\"";
    assert!(!mgr.has_session(made_up));
    assert_eq!(
        mgr.consume_ticket(made_up, "ticket").err(),
        Some(TerminalError::SessionNotFound {
            session_id: made_up.to_string()
        })
    );
    assert!(audit.snapshot().is_empty(), "{:?}", audit.snapshot());

    // A real session is found, and a wrong ticket for it is recorded from its own record.
    let created = mgr
        .create_session(CreateSessionRequest::default())
        .expect("create");
    assert!(mgr.has_session(&created.session_id));
    assert_eq!(
        mgr.consume_ticket(&created.session_id, "wrong").err(),
        Some(TerminalError::InvalidTicket)
    );
    let events = audit.snapshot();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1].kind, TerminalAuditKind::Rejected);
    assert_eq!(events[1].session_id.as_deref(), Some(created.session_id.as_str()));
    assert!(events
        .iter()
        .all(|e| e.session_id.as_deref() != Some(made_up)));
}

#[test]
fn idle_reaper_keeps_active_sessions_and_reaps_inactive_ones() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        idle_timeout_secs: 600,
        ..TerminalConfig::default()
    };
    let (mgr, backend, clock, audit) = test_harness(cfg);

    let s1 = mgr
        .create_session(CreateSessionRequest::default())
        .expect("s1");
    let _a1 = mgr.consume_ticket(&s1.session_id, &s1.ws_ticket).unwrap();

    let s2 = mgr
        .create_session(CreateSessionRequest::default())
        .expect("s2");
    let _a2 = mgr.consume_ticket(&s2.session_id, &s2.ws_ticket).unwrap();

    // Advance 400s and touch s1 only.
    clock.advance(Duration::from_secs(400));
    mgr.write_input(&s1.session_id, b"ls\n").unwrap();
    assert!(mgr.reap_idle_sessions().is_empty());

    // Advance another 250s -> s2 is idle for 650s (>= 600s), s1 is idle for 250s.
    clock.advance(Duration::from_secs(250));
    let reaped = mgr.reap_idle_sessions();
    assert_eq!(reaped, vec![s2.session_id.clone()]);
    assert!(!backend.spawned()[0].is_terminated());
    assert!(backend.spawned()[1].is_terminated());
    assert_eq!(mgr.list_sessions().len(), 1);
    assert_eq!(mgr.list_sessions()[0].session_id, s1.session_id);
    assert_eq!(mgr.list_sessions()[0].idle_secs, 250);

    // Advance another 400s -> s1 is now idle for 650s and gets reaped too.
    clock.advance(Duration::from_secs(400));
    let reaped2 = mgr.reap_idle_sessions();
    assert_eq!(reaped2, vec![s1.session_id.clone()]);
    assert!(backend.spawned()[0].is_terminated());
    assert!(mgr.list_sessions().is_empty());

    let expired_count = audit
        .snapshot()
        .iter()
        .filter(|e| e.kind == TerminalAuditKind::Expired)
        .count();
    assert_eq!(expired_count, 2);
}

#[test]
fn cwd_validation_blocks_parent_escapes_and_disallowed_roots() {
    let base = TempDir::new().unwrap();
    let allowed = base.path().join("workspace");
    let nested = allowed.join("demo-repo");
    let outside = base.path().join("outside");
    let a_file = allowed.join("notes.txt");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(&a_file, "hello").unwrap();

    let cfg = TerminalConfig {
        allowed_cwd_roots: vec![allowed.clone()],
        ..TerminalConfig::default()
    };
    let probe = FakeEnvProbe::default();

    // Allowed root and nested directory succeed.
    let ok_root = resolve_cwd_with_probe(Some(&allowed), &cfg, &probe).expect("root allowed");
    assert!(ok_root.is_dir());
    let ok_nested =
        resolve_cwd_with_probe(Some(&nested), &cfg, &probe).expect("nested dir allowed");
    assert!(ok_nested.starts_with(&ok_root));

    // Defaulting with no request cwd picks the first allowed root.
    let ok_default = resolve_cwd_with_probe(None, &cfg, &probe).expect("default allowed root");
    assert_eq!(ok_default, ok_root);

    // Escape via `..` into existing outside directory is rejected.
    let escape_existing = nested.join("..").join("..").join("outside");
    let err = resolve_cwd_with_probe(Some(&escape_existing), &cfg, &probe).unwrap_err();
    assert!(matches!(err, TerminalError::CwdNotAllowed(_)), "got {err:?}");

    // Escape via `..` into nonexistent directory is also rejected as CwdNotAllowed.
    let escape_missing = allowed.join("..").join("secret-missing");
    let err = resolve_cwd_with_probe(Some(&escape_missing), &cfg, &probe).unwrap_err();
    assert!(matches!(err, TerminalError::CwdNotAllowed(_)), "got {err:?}");

    // Direct sibling outside allowed root is rejected.
    let err = resolve_cwd_with_probe(Some(&outside), &cfg, &probe).unwrap_err();
    assert!(matches!(err, TerminalError::CwdNotAllowed(_)), "got {err:?}");

    // Relative `..` escape is rejected.
    let err = resolve_cwd_with_probe(Some(Path::new("../outside")), &cfg, &probe).unwrap_err();
    assert!(matches!(err, TerminalError::CwdNotAllowed(_)), "got {err:?}");

    // Regular file inside allowed root is rejected as InvalidCwd.
    let err = resolve_cwd_with_probe(Some(&a_file), &cfg, &probe).unwrap_err();
    assert!(matches!(err, TerminalError::InvalidCwd(_)), "got {err:?}");

    // Nonexistent directory inside allowed root is rejected as InvalidCwd.
    let err =
        resolve_cwd_with_probe(Some(&allowed.join("does-not-exist")), &cfg, &probe).unwrap_err();
    assert!(matches!(err, TerminalError::InvalidCwd(_)), "got {err:?}");

    // When no allowed_cwd_roots are configured, `..` traversal in request is still rejected.
    let open_cfg = TerminalConfig::default();
    let err = resolve_cwd_with_probe(Some(&escape_existing), &open_cfg, &probe).unwrap_err();
    assert!(matches!(err, TerminalError::CwdNotAllowed(_)), "got {err:?}");

    // Symlink escaping outside allowed root, and symlinked root alias (like macOS /var -> /private/var).
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let escape_link = allowed.join("link-out");
        symlink(&outside, &escape_link).unwrap();
        let err = resolve_cwd_with_probe(Some(&escape_link), &cfg, &probe).unwrap_err();
        assert!(matches!(err, TerminalError::CwdNotAllowed(_)), "got {err:?}");

        let alias_root = base.path().join("var-alias");
        symlink(&allowed, &alias_root).unwrap();
        let alias_cfg = TerminalConfig {
            allowed_cwd_roots: vec![alias_root.clone()],
            default_cwd: Some(alias_root.clone()),
            ..TerminalConfig::default()
        };
        let ok_alias = resolve_cwd_with_probe(Some(&alias_root), &alias_cfg, &probe)
            .expect("symlinked root alias allowed");
        assert_eq!(ok_alias, ok_root);
        let ok_alias_nested =
            resolve_cwd_with_probe(Some(&alias_root.join("demo-repo")), &alias_cfg, &probe)
                .expect("nested path through symlinked root alias allowed");
        assert_eq!(ok_alias_nested, ok_nested);
        let err_alias_escape = resolve_cwd_with_probe(
            Some(&alias_root.join("..").join("secret-missing")),
            &alias_cfg,
            &probe,
        )
        .unwrap_err();
        assert!(
            matches!(err_alias_escape, TerminalError::CwdNotAllowed(_)),
            "got {err_alias_escape:?}"
        );
    }
}

#[test]
fn shell_resolution_follows_unix_and_windows_fallback_chains() {
    // Unix: $SHELL -> /bin/bash -> /bin/sh
    let mut probe = FakeEnvProbe::default();
    probe.vars.insert("SHELL".into(), "/usr/bin/zsh".into());
    probe.executables.insert(PathBuf::from("/usr/bin/zsh"));
    probe.executables.insert(PathBuf::from("/bin/bash"));
    assert_eq!(
        resolve_shell_with_probe(None, None, &probe, false).unwrap(),
        "/usr/bin/zsh"
    );

    // Unix: invalid/missing $SHELL falls back to /bin/bash.
    probe.vars.insert("SHELL".into(), "/missing/fish".into());
    assert_eq!(
        resolve_shell_with_probe(None, None, &probe, false).unwrap(),
        "/bin/bash"
    );

    // Unix: missing /bin/bash falls back to /bin/sh.
    probe.executables.remove(Path::new("/bin/bash"));
    assert_eq!(
        resolve_shell_with_probe(None, None, &probe, false).unwrap(),
        "/bin/sh"
    );

    // Windows: pwsh -> powershell.exe -> cmd.exe
    let mut win_probe = FakeEnvProbe::default();
    win_probe
        .path_bins
        .insert("pwsh.exe".into(), PathBuf::from(r"C:\Tools\pwsh.exe"));
    win_probe.path_bins.insert(
        "powershell.exe".into(),
        PathBuf::from(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
    );
    assert_eq!(
        resolve_shell_with_probe(None, None, &win_probe, true).unwrap(),
        r"C:\Tools\pwsh.exe"
    );

    win_probe.path_bins.remove("pwsh.exe");
    assert_eq!(
        resolve_shell_with_probe(None, None, &win_probe, true).unwrap(),
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
    );

    win_probe.path_bins.remove("powershell.exe");
    assert_eq!(
        resolve_shell_with_probe(None, None, &win_probe, true).unwrap(),
        "cmd.exe"
    );

    // Explicit config or request overrides work and reject unsafe metacharacters.
    assert_eq!(
        resolve_shell_with_probe(Some("/bin/zsh"), Some("/bin/bash"), &probe, false).unwrap(),
        "/bin/zsh"
    );
    for bad in ["", "   ", "-c", "bash;rm -rf /", "sh | cat", "bash\nid"] {
        assert!(
            validate_shell_name(bad).is_err(),
            "shell `{bad}` should be rejected"
        );
    }
}

#[test]
fn quick_command_presets_validate_and_spawn_exact_safe_argv() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        shell: Some("/bin/bash".into()),
        ..TerminalConfig::default()
    };
    let (mgr, backend, _clock, _audit) = test_harness(cfg);

    // Every preset round-trips cleanly through parse() and serde.
    assert_eq!(QuickCommand::all_infos().len(), QuickCommand::ALL.len());
    for preset in QuickCommand::ALL {
        let parsed = QuickCommand::parse(preset.id()).expect("parse id");
        assert_eq!(parsed, *preset);
        let json = serde_json::to_string(preset).unwrap();
        let back: QuickCommand = serde_json::from_str(&json).unwrap();
        assert_eq!(back, *preset);
        let words = preset.info();
        assert!(![words.id, words.label, words.description, words.command_preview].contains(&""), "{preset:?}");
        let (program, _) = preset.resolve_command_with_probe("/bin/bash", &FakeEnvProbe::default());
        assert_eq!(program == "/bin/bash", *preset == QuickCommand::Shell, "{preset:?}");
    }
    assert!(matches!(
        QuickCommand::parse("rm-rf-everything"),
        Err(TerminalError::UnknownQuickCommand(_))
    ));

    for (preset, program, args) in [
        (QuickCommand::CodexLogin, "codex", &["login"][..]),
        (QuickCommand::ClaudeLogin, "claude", &["auth", "login"]),
        (QuickCommand::AgyLogin, "agy", &["login", "--no-browser"]),
        (QuickCommand::GrokLogin, "grok", &["login", "--device-code"]),
        (QuickCommand::CursorLogin, "cursor-agent", &["login"]),
        (QuickCommand::QwenLogin, "qwen", &[]),
    ] {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        assert_eq!(
            preset.resolve_command_with_probe("/bin/bash", &FakeEnvProbe::default()),
            (program.to_string(), args)
        );
    }

    // Verify exact safe argv for FreeHand ChatGPT login (--no-browser per headless web terminal),
    // Anthropic/OpenAI login, status/doctor, and Eva commands.
    let probe = FakeEnvProbe::default();
    assert_eq!(
        QuickCommand::FreehandLoginChatgpt.resolve_command_with_probe("/bin/bash", &probe),
        ("freehand".into(), vec!["login".into(), "--no-browser".into()])
    );
    assert_eq!(
        QuickCommand::FreehandLoginAnthropic.resolve_command_with_probe("/bin/bash", &probe),
        ("freehand".into(), vec!["login".into(), "anthropic".into()])
    );
    assert_eq!(
        QuickCommand::FreehandLoginOpenai.resolve_command_with_probe("/bin/bash", &probe),
        ("freehand".into(), vec!["login".into(), "openai".into()])
    );
    assert_eq!(
        QuickCommand::FreehandLoginCopilot.resolve_command_with_probe("/bin/bash", &probe),
        ("freehand".into(), vec!["login".into(), "copilot".into()])
    );
    assert_eq!(
        QuickCommand::FreehandLoginVertex.resolve_command_with_probe("/bin/bash", &probe),
        (
            "freehand".into(),
            vec!["login".into(), "vertex".into(), "--default".into()]
        )
    );
    assert_eq!(
        QuickCommand::FreehandStatus.resolve_command_with_probe("/bin/bash", &probe),
        ("freehand".into(), vec!["status".into()])
    );
    assert_eq!(
        QuickCommand::FreehandDoctor.resolve_command_with_probe("/bin/bash", &probe),
        ("freehand".into(), vec!["doctor".into()])
    );
    assert_eq!(
        QuickCommand::EvaPluginsList.resolve_command_with_probe("/bin/bash", &probe),
        ("eva".into(), vec!["plugins".into(), "list".into()])
    );
    assert_eq!(
        QuickCommand::EvaDoctor.resolve_command_with_probe("/bin/bash", &probe),
        ("eva".into(), vec!["doctor".into()])
    );

    // Manager spawns the preset command cleanly via the PTY backend.
    let created = mgr
        .create_session(CreateSessionRequest {
            quick_command: Some(QuickCommand::FreehandLoginChatgpt),
            ..Default::default()
        })
        .expect("spawn preset session");
    assert_eq!(created.command, "freehand-login-chatgpt");
    let spec = backend.spawned().pop().unwrap().spec();
    assert_eq!(spec.program, "freehand");
    assert_eq!(spec.args, vec!["login", "--no-browser"]);
}

#[test]
fn environment_sanitization_blocks_loader_and_shell_injection_vars() {
    let mut ok_env = BTreeMap::new();
    ok_env.insert("LANG".into(), "C.UTF-8".into());
    ok_env.insert("EVA_HOME".into(), "/home/user/.eva-runtime".into());
    assert_eq!(sanitize_env(&ok_env).unwrap(), ok_env);

    for bad_key in [
        "LD_PRELOAD",
        "ld_preload",
        "DYLD_INSERT_LIBRARIES",
        "BASH_ENV",
        "PROMPT_COMMAND",
        "BAD=KEY",
        "",
    ] {
        let mut env = BTreeMap::new();
        env.insert(bad_key.into(), "1".into());
        assert!(
            matches!(sanitize_env(&env), Err(TerminalError::InvalidEnvironment(_))),
            "key `{bad_key}` must be rejected"
        );
    }

    let mut nul_val = BTreeMap::new();
    nul_val.insert("FOO".into(), "a\0b".into());
    assert!(matches!(
        sanitize_env(&nul_val),
        Err(TerminalError::InvalidEnvironment(_))
    ));
}

#[test]
fn wire_protocol_frames_and_utf8_stream_decoder_round_trip() {
    let client_frames = vec![
        ClientFrame::Auth {
            ticket: "abc123".into(),
        },
        ClientFrame::Input {
            data: "ls -la\r".into(),
        },
        ClientFrame::Resize {
            cols: 120,
            rows: 36,
        },
        ClientFrame::Signal {
            name: "SIGINT".into(),
        },
        ClientFrame::Ping,
    ];
    for frame in client_frames {
        let json = frame.to_json().expect("serialize client frame");
        let parsed = ClientFrame::from_json(&json).expect("deserialize client frame");
        assert_eq!(parsed, frame);
    }

    let server_frames = vec![
        ServerFrame::Ready {
            session_id: "sid-1".into(),
            cols: 80,
            rows: 24,
            shell: "/bin/bash".into(),
            cwd: "/home/user/demo-repo".into(),
        },
        ServerFrame::Output {
            data: "\x1b[32mok\x1b[0m\r\n".into(),
        },
        ServerFrame::Exit { code: 0 },
        ServerFrame::Error {
            message: "The terminal ticket has expired.".into(),
        },
        ServerFrame::Pong,
    ];
    for frame in server_frames {
        let json = frame.to_json().expect("serialize server frame");
        let parsed = ServerFrame::from_json(&json).expect("deserialize server frame");
        assert_eq!(parsed, frame);
    }

    // Signal parsing covers canonical and shorthand names.
    assert_eq!(PtySignal::parse("sigint").unwrap(), PtySignal::SigInt);
    assert_eq!(PtySignal::parse("ctrl-c").unwrap(), PtySignal::SigInt);
    assert_eq!(PtySignal::parse("EOF").unwrap(), PtySignal::Eof);
    assert_eq!(PtySignal::parse("SIGTERM").unwrap(), PtySignal::SigTerm);
    assert!(PtySignal::parse("SIGBOGUS").is_err());

    // Constant-time compare handles equal, differing, and mismatched lengths.
    assert!(constant_time_eq(b"secret", b"secret"));
    assert!(!constant_time_eq(b"secret", b"secrex"));
    assert!(!constant_time_eq(b"secret", b"secret1"));

    // UTF-8 stream decoder reassembles a 3-byte box-drawing glyph (`─` = E2 94 80) split across reads.
    let mut dec = Utf8StreamDecoder::new();
    let part1 = dec.push(&[b'A', 0xE2, 0x94]);
    let part2 = dec.push(&[0x80, b'B']);
    assert_eq!(part1, "A");
    assert_eq!(part2, "─B");
    assert_eq!(dec.finish(), "");
}

#[test]
fn dropping_manager_terminates_all_open_sessions() {
    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        ..TerminalConfig::default()
    };
    let (mgr, backend, _clock, audit) = test_harness(cfg);
    let _s1 = mgr.create_session(CreateSessionRequest::default()).unwrap();
    let _s2 = mgr.create_session(CreateSessionRequest::default()).unwrap();
    let handles = backend.spawned();
    assert_eq!(handles.len(), 2);

    drop(mgr);

    assert!(handles.iter().all(|h| h.is_terminated()));
    let closed_count = audit
        .snapshot()
        .iter()
        .filter(|e| e.kind == TerminalAuditKind::Closed)
        .count();
    assert_eq!(closed_count, 2);
}

// ---------------------------------------------------------------------------------------------
// Real Native PTY Smoke Tests (Linux, macOS, and Windows ConPTY)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn native_pty_smoke_test_runs_echo_and_exits_cleanly() {
    let dir = TempDir::new().unwrap();
    let cwd = dir.path().to_path_buf();
    let marker = "EVA_PTY_SMOKE_42";

    let (program, args) = if cfg!(windows) {
        (
            "cmd.exe".to_string(),
            vec!["/C".to_string(), format!("echo {marker}")],
        )
    } else {
        (
            "/bin/sh".to_string(),
            vec!["-c".to_string(), format!("printf '{marker}\\n'")],
        )
    };

    let backend = NativePtyBackend::new();
    let process = backend
        .spawn(&PtySpawnSpec {
            program,
            args,
            cwd,
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            size: PtySize { cols: 80, rows: 24 },
        })
        .expect("spawn real PTY command");

    let mut sub = process.attach();
    let mut decoder = Utf8StreamDecoder::new();
    let mut collected = decoder.push(&sub.initial_output);
    let mut exit_code = sub.exit_code;

    if exit_code.is_none() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, sub.receiver.recv()).await {
                Ok(Ok(PtyEvent::Output(bytes))) => {
                    collected.push_str(&decoder.push(&bytes));
                }
                Ok(Ok(PtyEvent::Exit(code))) => {
                    exit_code = Some(code);
                    break;
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => break,
                Err(_) => break,
            }
        }
    }
    collected.push_str(&decoder.finish());

    assert_eq!(
        exit_code,
        Some(0),
        "native PTY command did not exit 0; output={collected:?}"
    );
    assert!(
        collected.contains(marker),
        "expected native PTY output to contain `{marker}`, got: {collected:?}"
    );
}

#[tokio::test]
async fn native_pty_manager_interactive_input_resize_and_exit() {
    let dir = TempDir::new().unwrap();
    let shell = if cfg!(windows) {
        "cmd.exe".to_string()
    } else {
        "/bin/sh".to_string()
    };
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        shell: Some(shell),
        allowed_cwd_roots: vec![dir.path().to_path_buf()],
        ..TerminalConfig::default()
    };
    let mgr = TerminalManager::new(cfg);

    let created = mgr
        .create_session(CreateSessionRequest {
            cols: Some(80),
            rows: Some(24),
            ..Default::default()
        })
        .expect("create real PTY session");
    let mut attached = mgr
        .consume_ticket(&created.session_id, &created.ws_ticket)
        .expect("attach real PTY session");

    // Live resize on real OS PTY / ConPTY.
    mgr.resize(&created.session_id, 100, 30)
        .expect("resize live PTY");

    // Send an interactive command + exit through the real PTY stdin.
    let marker = "EVA_INTERACTIVE_PTY_99";
    let cmd_line = if cfg!(windows) {
        format!("echo {marker}\r\nexit 0\r\n")
    } else {
        format!("printf '{marker}\\n'; exit 0\n")
    };
    mgr.write_input(&created.session_id, cmd_line.as_bytes())
        .expect("write interactive command");

    let mut decoder = Utf8StreamDecoder::new();
    let mut collected = decoder.push(&attached.initial_output);
    let mut exit_code = attached.exit_code;

    if exit_code.is_none() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout_at(deadline, attached.events.recv()).await {
                Ok(Ok(PtyEvent::Output(bytes))) => {
                    collected.push_str(&decoder.push(&bytes));
                }
                Ok(Ok(PtyEvent::Exit(code))) => {
                    exit_code = Some(code);
                    break;
                }
                Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => break,
                Err(_) => break,
            }
        }
    }
    collected.push_str(&decoder.finish());

    assert_eq!(
        exit_code,
        Some(0),
        "interactive native PTY did not exit 0; output={collected:?}"
    );
    assert!(
        collected.contains(marker),
        "expected interactive native PTY output to contain `{marker}`, got: {collected:?}"
    );

    mgr.close_session(&created.session_id)
        .expect("close finished session");
}

/// The service names the shells it opened, and a shell gets none of what is taken out for it.
#[cfg(unix)]
#[tokio::test]
async fn a_shell_is_named_while_it_runs_and_starts_without_what_is_taken_out() {
    let dir = TempDir::new().unwrap();
    let mgr = TerminalManager::new(TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        shell: Some("/bin/sh".into()),
        allowed_cwd_roots: vec![dir.path().to_path_buf()],
        ..TerminalConfig::default()
    });
    assert!(mgr.shells().is_empty());
    // cargo sets this one for a test.
    let kept = env!("CARGO_PKG_NAME");
    for (take_out, expected) in [(vec![], kept), (vec!["CARGO_PKG_NAME".to_string()], "")] {
        std::env::set_var("CARGO_PKG_NAME", kept);
        let created = mgr.create_session(CreateSessionRequest { env_remove: take_out, ..Default::default() }).unwrap();
        let mut attached = mgr.consume_ticket(&created.session_id, &created.ws_ticket).unwrap();
        let shells = mgr.shells();
        mgr.write_input(&created.session_id, b"printf '%s' \"$$ $CARGO_PKG_NAME\" > said; exit 0\n").unwrap();
        let end = tokio::time::Instant::now() + Duration::from_secs(20);
        while attached.exit_code.is_none() {
            match tokio::time::timeout_at(end, attached.events.recv()).await.expect("the shell ends") {
                Ok(PtyEvent::Exit(code)) => attached.exit_code = Some(code),
                Err(broadcast::error::RecvError::Closed) => break,
                _ => {}
            }
        }
        let said = fs::read_to_string(dir.path().join("said")).unwrap();
        assert_eq!(said.split_once(' '), Some((shells[0].to_string().as_str(), expected)));
        assert_eq!(shells.len(), 1);
        assert!(mgr.shells().is_empty(), "it has ended");
        mgr.close_session(&created.session_id).unwrap();
    }
}

#[test]
fn preset_spawn_failures_map_typed_errors_and_audit_without_leaking_paths() {
    assert_eq!(QuickCommand::Shell.program_label(), None);
    for preset in QuickCommand::ALL
        .iter()
        .copied()
        .filter(|p| *p != QuickCommand::Shell)
    {
        let label = preset
            .program_label()
            .expect("helper preset must have a static label");
        assert!(
            !label.is_empty() && !label.contains('/') && !label.contains('\\'),
            "{preset:?}"
        );
    }

    let dir = TempDir::new().unwrap();
    let cfg = TerminalConfig {
        default_cwd: Some(dir.path().to_path_buf()),
        ..Default::default()
    };
    let backend = Arc::new(FakePtyBackend::new());
    let audit = Arc::new(RecordingAuditSink::default());
    let mut probe = FakeEnvProbe::default();
    probe.vars.insert("SHELL".into(), "/bin/bash".into());
    probe.executables.insert(PathBuf::from("/bin/bash"));
    probe
        .path_bins
        .insert("pwsh.exe".into(), PathBuf::from(r"C:\Tools\pwsh.exe"));
    let home = PathBuf::from(if cfg!(windows) {
        r"C:\Users\demo"
    } else {
        "/home/user"
    });
    let resolved_freehand = home
        .join(".local/bin")
        .join(format!("freehand{}", std::env::consts::EXE_SUFFIX));
    probe.home = Some(home);
    probe.executables.insert(resolved_freehand.clone());
    let mgr = TerminalManager::with_dependencies(
        cfg,
        backend.clone(),
        Arc::new(FakeClock::new()),
        Arc::new(probe),
        audit.clone(),
    );

    let resolved_str = resolved_freehand.to_string_lossy().into_owned();
    let dir_str = dir.path().to_string_lossy().into_owned();
    let untrusted_shell = if cfg!(windows) {
        r"C:\untrusted\custom-shell.exe"
    } else {
        "/untrusted/custom-shell"
    };
    let custom_path = if cfg!(windows) {
        r"C:\missing-bin"
    } else {
        "/missing-bin"
    };

    for (preset, label, forbidden_args) in [
        (
            QuickCommand::FreehandLoginVertex,
            "FreeHand",
            &["login", "vertex", "--default"][..],
        ),
        (
            QuickCommand::FreehandLoginChatgpt,
            "FreeHand",
            &["login", "--no-browser"],
        ),
        (QuickCommand::ClaudeLogin, "Claude Code", &["auth", "login"]),
        (QuickCommand::CodexLogin, "Codex", &["login"]),
        (
            QuickCommand::OmpLoginCodex,
            "OMP",
            &["login", "openai-codex"],
        ),
        (QuickCommand::EvaDoctor, "Eva CLI", &["doctor"]),
        (QuickCommand::CopilotLogin, "GitHub Copilot", &["login"]),
    ] {
        backend.fail_next(TerminalError::CommandSpawnFailed);
        let err = mgr
            .create_session(CreateSessionRequest {
                quick_command: Some(preset),
                shell: Some(untrusted_shell.into()),
                env: BTreeMap::from([("PATH".into(), custom_path.into())]),
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(err, TerminalError::ProgramUnavailable { program: label });
        assert_eq!(
            (err.http_status_code(), err.code()),
            (404, "program_not_found")
        );
        let expected = format!(
            "Eva could not start {label}. Check that it is installed and available to Eva."
        );
        let msg = err.to_string();
        assert_eq!(msg, expected);
        let ev = audit.snapshot().pop().unwrap();
        assert_eq!(
            (ev.kind, ev.detail.as_str(), ev.command.as_deref()),
            (
                TerminalAuditKind::Rejected,
                expected.as_str(),
                Some(preset.id())
            )
        );
        for text in [&msg, &ev.detail] {
            for bad in [
                "/",
                "\\",
                "PATH",
                "untrusted",
                resolved_str.as_str(),
                custom_path,
                dir_str.as_str(),
            ]
            .into_iter()
            .chain(forbidden_args.iter().copied())
            {
                assert!(!text.contains(bad), "leaked `{bad}` in `{text}`");
            }
        }
    }

    for (preset, injected, shell, expected_msg) in [
        (
            QuickCommand::Shell,
            TerminalError::CommandSpawnFailed,
            Some(untrusted_shell),
            "Could not start the terminal process.",
        ),
        (
            QuickCommand::FreehandLoginVertex,
            TerminalError::SpawnFailed("openpty failed".into()),
            None,
            "Could not start the terminal process: openpty failed",
        ),
    ] {
        backend.fail_next(injected.clone());
        let err = mgr
            .create_session(CreateSessionRequest {
                quick_command: Some(preset),
                shell: shell.map(str::to_string),
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(err, injected);
        assert_eq!((err.http_status_code(), err.code()), (500, "spawn_failed"));
        assert_eq!(err.to_string(), expected_msg);
        let ev = audit.snapshot().pop().unwrap();
        assert_eq!(
            (ev.kind, ev.detail.as_str()),
            (TerminalAuditKind::Rejected, expected_msg)
        );
        for bad in ["untrusted", resolved_str.as_str(), dir_str.as_str()] {
            assert!(
                !ev.detail.contains(bad),
                "leaked `{bad}` in `{}`",
                ev.detail
            );
        }
    }

    assert!(mgr.list_sessions().is_empty());
}

#[test]
fn native_pty_missing_program_returns_command_spawn_failed_without_path_leak() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join(format!(
        "eva-nonexistent-helper-9f4c2b{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert!(missing.is_absolute());
    assert!(!missing.exists());
    let missing_str = missing.to_string_lossy().into_owned();
    let dir_str = dir.path().to_string_lossy().into_owned();

    let err = NativePtyBackend::new()
        .spawn(&PtySpawnSpec {
            program: missing_str.clone(),
            args: vec!["--missing-arg".into()],
            cwd: dir.path().to_path_buf(),
            env: BTreeMap::new(),
            env_remove: Vec::new(),
            size: PtySize::default(),
        })
        .err()
        .expect("spawning nonexistent program must fail");

    assert_eq!(err, TerminalError::CommandSpawnFailed);
    assert_eq!((err.http_status_code(), err.code()), (500, "spawn_failed"));
    let msg = err.to_string();
    assert_eq!(msg, "Could not start the terminal process.");
    for forbidden in [
        missing_str.as_str(),
        dir_str.as_str(),
        "eva-nonexistent-helper-9f4c2b",
        "--missing-arg",
        "/",
        "\\",
        "PATH",
    ] {
        assert!(!msg.contains(forbidden), "leaked `{forbidden}` in `{msg}`");
    }
}
