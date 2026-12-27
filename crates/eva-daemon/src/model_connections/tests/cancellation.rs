//! Stop and End must take effect while a blocking provider is still waiting.
//! No elapsed-time sleeps determine which operation wins.
use super::*;
use std::sync::mpsc;
use tokio::sync::oneshot;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);

struct Block {
    entered: oneshot::Sender<()>,
    release: mpsc::Receiver<()>,
    finished: oneshot::Sender<()>,
}

#[derive(Default)]
struct Gate(Mutex<Option<Block>>);

struct Pause {
    entered: oneshot::Receiver<()>,
    release: mpsc::Sender<()>,
    finished: oneshot::Receiver<()>,
}

impl Gate {
    fn arm(&self) -> Pause {
        let (entered, waiting) = oneshot::channel();
        let (release, resume) = mpsc::channel();
        let (finished, done) = oneshot::channel();
        let old = self.0.lock().unwrap().replace(Block {
            entered,
            release: resume,
            finished,
        });
        assert!(old.is_none());
        Pause {
            entered: waiting,
            release,
            finished: done,
        }
    }

    fn block_once(&self) -> bool {
        let pending = self.0.lock().unwrap().take();
        let Some(block) = pending else { return false };
        let _ = block.entered.send(());
        // Dropping Pause on test failure also unblocks the worker.
        let _ = block.release.recv_timeout(Duration::from_secs(20));
        let _ = block.finished.send(());
        true
    }
}

impl Pause {
    async fn wait(&mut self) {
        timeout(WAIT, &mut self.entered)
            .await
            .expect("provider was never reached")
            .unwrap();
    }
    async fn release(self) {
        self.release
            .send(())
            .expect("provider returned before release");
        timeout(WAIT, self.finished)
            .await
            .expect("provider did not return")
            .unwrap();
    }
}

#[derive(Default)]
struct Delayed {
    fixture: Fixture,
    check_gate: Gate,
    chat_gate: Gate,
    checks: AtomicUsize,
    reject_check: AtomicUsize,
}

impl Provider for Delayed {
    fn check(&self, key: &str) -> Result<()> {
        let n = self.checks.fetch_add(1, Ordering::SeqCst) + 1;
        self.check_gate.block_once();
        if self.reject_check.load(Ordering::SeqCst) == n {
            return Err(PROVIDER);
        }
        self.fixture.check(key)
    }

    fn chat(&self, key: &str, body: Value) -> ChatResult {
        let result = self.fixture.chat(key, body);
        if self.chat_gate.block_once() {
            return Err(PROVIDER.into());
        }
        result
    }

    fn exchange(&self, code: &str, verifier: &str) -> Result<String> {
        self.fixture.exchange(code, verifier)
    }
}

fn accounts(scratch: &Scratch) -> (Arc<Accounts>, Arc<Delayed>, String) {
    let (mut accounts, _) = scratch.accounts(0);
    let provider = Arc::new(Delayed::default());
    // Scratch installed a MemoryVault. Replace only the in-memory provider.
    Arc::get_mut(&mut accounts).unwrap().provider = provider.clone();
    let id = accounts
        .save(accounts.target("First", "").unwrap(), A)
        .unwrap();
    (accounts, provider, id)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlap_reports_busy_without_pausing_the_model_or_starting_a_second_request() {
    let scratch = Scratch::new();
    let (accounts, provider, id) = accounts(&scratch);
    let bridge = Bridge::start(accounts, &id, "ws_4444444444", HarnessKind::Omp)
        .await
        .unwrap();
    bridge.pin_omp_work(None).unwrap();
    bridge.enable().unwrap();
    let url = format!("{}/chat/completions", bridge.base);
    let mut pause = provider.chat_gate.arm();
    let first_url = url.clone();
    let first = tokio::spawn(async move { post_model(&first_url, message()).await });
    pause.wait().await;
    let (status, body) = post_model(&url, message()).await;
    assert_eq!(status, 400);
    assert!(body.contains(MODEL_BUSY) && !body.contains("paused"));
    assert_eq!(provider.fixture.calls(), 1);
    assert!(bridge.reason().is_none());
    bridge.disable();
    pause.release().await;
    assert_eq!(first.await.unwrap().0, 400);
    bridge.enable().unwrap();
    assert_eq!(post_model(&url, message()).await.0, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_chat_cannot_block_or_fail_the_next_turn() {
    let scratch = Scratch::new();
    let (accounts, provider, id) = accounts(&scratch);
    let bridge = Bridge::start(accounts, &id, "ws_4444444444", HarnessKind::Omp)
        .await
        .unwrap();
    let url = format!("{}/chat/completions", bridge.base);
    bridge.enable().unwrap();
    let mut pause = provider.chat_gate.arm();
    let old_url = url.clone();
    let old = tokio::spawn(async move { post_model(&old_url, message()).await });
    pause.wait().await;

    bridge.disable();
    bridge.enable().unwrap();
    let cancelled = timeout(WAIT, old)
        .await
        .expect("client waited for the obsolete call")
        .unwrap();
    assert_eq!(cancelled.0, 400);
    let fresh = timeout(WAIT, post_model(&url, message()))
        .await
        .expect("new turn blocked");
    assert_eq!(fresh.0, 200);
    assert!(fresh.1.contains("[DONE]"));
    assert_eq!(provider.fixture.calls(), 2);

    // The upstream failure belongs to the old turn, even though it arrives last.
    pause.release().await;
    assert_eq!(bridge.reason(), None);
    assert_eq!(post_model(&url, message()).await.0, 200);
    assert_eq!(bridge.reason(), None);
    assert_eq!(provider.fixture.calls(), 3);
}

async fn cancel_preflight(mgr: &Arc<WorkSessionManager>, provider: &Delayed, id: &str, end: bool) {
    let before = provider.fixture.calls();
    let mut pause = provider.check_gate.arm();
    let sender = mgr.clone();
    let session = id.to_owned();
    let pending = tokio::spawn(async move {
        sender
            .send_input("owner", &session, "send", "Cancelled", None)
            .await
    });
    pause.wait().await;
    let stopped = timeout(WAIT, async {
        if end {
            mgr.end_session("owner", id).await
        } else {
            mgr.interrupt("owner", id).await
        }
    })
    .await
    .expect("cancellation waited for the held check")
    .unwrap();
    assert_eq!(stopped.status, if end { "ended" } else { "idle" });
    let outcome = timeout(WAIT, pending)
        .await
        .expect("sender did not cancel")
        .unwrap();
    assert!(matches!(
        outcome,
        Err(work_sessions::WorkSessionError::Conflict {
            code: "input_cancelled",
            ..
        })
    ));
    pause.release().await;
    let after = mgr.get_session(id).unwrap();
    assert_eq!(after.status, stopped.status);
    assert_eq!(after.live, !end);
    assert_eq!(after.queue_len, 0);
    assert_eq!(provider.fixture.calls(), before);
    let events = mgr.list_events(id, 0, 100).unwrap();
    assert_eq!(
        events.iter().filter(|e| e.kind == "user_message").count(),
        before
    );
    assert!(!events.iter().any(|e| e.payload["message"] == "Cancelled"));
}

// One native build covers Stop, subsequent delivery, End and a failed initial
// send. Keeping the same project lets us check the last working profile too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_and_end_cancel_preflight_and_failed_first_send_preserves_profile() {
    let scratch = Scratch::new();
    let (accounts, provider, id) = accounts(&scratch);
    let folder = scratch.0.join("Demo Project");
    std::fs::create_dir(&folder).unwrap();
    let projects::AddOutcome::Added(project) =
        projects::add_project(&accounts.db, &folder, Some("demo")).unwrap()
    else {
        panic!()
    };
    let mut manager = WorkSessionManager::new(accounts.cfg.clone(), accounts.db.clone());
    manager.accounts = accounts.clone();
    manager.set_test_bin("omp", portable::compile_omp(&scratch));
    let mgr = Arc::new(manager);
    let request = |connection: String| CreateWorkSessionRequest {
        project_id: Some(project.id.clone()),
        harness: Some("omp".into()),
        preset: Some("default".into()),
        trust_mode: Some("strict".into()),
        model_connection: Some(connection),
        prompt: Some("First".into()),
        ..Default::default()
    };
    let first = mgr
        .create_session("owner", request(id.clone()))
        .await
        .unwrap();
    portable::wait_for_replies(&mgr, &first.id, 1).await;

    cancel_preflight(&mgr, &provider, &first.id, false).await;
    mgr.send_input("owner", &first.id, "send", "Second", None)
        .await
        .unwrap();
    portable::wait_for_replies(&mgr, &first.id, 2).await;
    assert_eq!(
        mgr.get_session(&first.id).unwrap().harness_session_id,
        first.harness_session_id
    );
    assert_eq!(
        provider.fixture.calls.lock().unwrap()[1].1["messages"],
        json!([
            {"role":"user","content":"First"},
            {"role":"assistant","content":"Sample answer"},
            {"role":"user","content":"Second"}
        ])
    );

    cancel_preflight(&mgr, &provider, &first.id, true).await;
    let profile = || {
        work_sessions::db_get_profile(&accounts.db, &project.id)
            .unwrap()
            .unwrap()
    };
    let original = profile();
    assert_eq!(original.model_connection, id);
    let other = accounts
        .save(accounts.target("Other", "").unwrap(), B)
        .unwrap();
    // Allow launch verification and fail the subsequent prompt verification.
    let reject = provider.checks.load(Ordering::SeqCst) + 2;
    provider.reject_check.store(reject, Ordering::SeqCst);
    let failed = mgr.create_session("owner", request(other.clone())).await;
    assert!(matches!(
        failed,
        Err(work_sessions::WorkSessionError::Conflict {
            code: "model_unavailable",
            ..
        })
    ));
    assert_eq!(provider.checks.load(Ordering::SeqCst), reject);
    let stopped = mgr
        .list_sessions(10)
        .unwrap()
        .into_iter()
        .find(|row| row.model_connection == other)
        .expect("the replacement reached launch before the prompt check failed");
    assert_eq!(stopped.status, "failed");
    assert!(!mgr
        .list_events(&stopped.id, 0, 100)
        .unwrap()
        .iter()
        .any(|e| e.kind == "user_message"));
    assert_eq!(provider.fixture.calls(), 2);
    assert_eq!(profile(), original);
}
