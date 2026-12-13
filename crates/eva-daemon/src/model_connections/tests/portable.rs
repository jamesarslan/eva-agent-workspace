//! Native child on every supported desktop, including Windows. Exercises the
//! real Work manager, RPC client and loopback relay with the in-memory provider.
use super::{work_sessions, CreateWorkSessionRequest, Scratch, WorkSessionManager, A, MODEL};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

pub(super) fn compile_omp(scratch: &Scratch) -> PathBuf {
    let executable = scratch
        .0
        .join(format!("omp fixture{}", std::env::consts::EXE_SUFFIX));
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/omp_rpc_fixture.rs"
    );
    let status = Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .current_dir(&scratch.0)
        .arg("--edition=2021")
        .arg(source)
        .arg("-o")
        .arg(&executable)
        .status()
        .expect("rustc is needed for the native OMP fixture");
    assert!(status.success(), "could not compile the OMP fixture");
    executable
}

pub(super) async fn wait_for_replies(mgr: &WorkSessionManager, id: &str, count: usize) {
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let session = mgr.get_session(id).unwrap();
            assert!(session.live, "fixture stopped before its reply");
            if session.status == "idle" {
                let events = mgr.list_events(id, 0, 100).unwrap();
                if events
                    .iter()
                    .filter(|e| e.kind == "assistant_text" && e.payload["text"] == "Sample answer")
                    .count()
                    == count
                {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("OMP did not finish its synthetic turn");
}

fn assert_model_mismatch<T>(result: Result<T, work_sessions::WorkSessionError>, expected: &str) {
    let Err(work_sessions::WorkSessionError::Conflict { code, message }) = result else {
        panic!("expected a model mismatch");
    };
    assert_eq!(code, expected);
    assert!(message.contains("OMP could not confirm"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_omp_resumes_the_same_conversation_and_refuses_a_changed_model() {
    let scratch = Scratch::new();
    let binary = compile_omp(&scratch);
    let cwd = scratch.0.join("Demo Project");
    fs::create_dir(&cwd).unwrap();
    // Scratch supplies a temporary database, MemoryVault and Fixture provider.
    let (accounts, fixture) = scratch.accounts(0);
    let account = accounts
        .save(accounts.target("Demo", "").unwrap(), A)
        .unwrap();
    let launch = || {
        let mut manager = WorkSessionManager::new(accounts.cfg.clone(), accounts.db.clone());
        manager.accounts = accounts.clone();
        manager.set_test_bin("omp", binary.clone());
        Arc::new(manager)
    };
    let mgr = launch();
    let first = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                cwd: Some(cwd.display().to_string()),
                harness: Some("omp".into()),
                preset: Some("default".into()),
                trust_mode: Some("strict".into()),
                model_connection: Some(account.clone()),
                prompt: Some("First".into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let id = &first.id;
    wait_for_replies(&mgr, id, 1).await;
    assert_eq!(fixture.calls(), 1);
    assert!(first.harness_session_id.is_some());

    mgr.simulate_daemon_stop().await;
    drop(mgr);
    assert_eq!(work_sessions::recover_interrupted(&accounts.db).unwrap(), 1);
    let mgr = launch();
    assert!(mgr.get_session(id).unwrap().resumable);
    let resumed = mgr.resume_session("owner", id).await.unwrap();
    assert_eq!(resumed.harness_session_id, first.harness_session_id);
    assert_eq!(resumed.model_connection, account);
    assert_eq!(resumed.trust_mode, "strict");
    assert_eq!(fixture.calls(), 1);
    mgr.send_input("owner", id, "send", "Second", None)
        .await
        .unwrap();
    wait_for_replies(&mgr, id, 2).await;
    {
        let calls = fixture.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (key, body) in calls.iter() {
            assert!(key == A);
            assert_eq!(body["model"], MODEL);
            assert_eq!(
                body["provider"]["max_price"],
                json!({"prompt":0,"completion":0,"request":0})
            );
        }
        assert_eq!(
            calls[0].1["messages"],
            json!([{"role":"user","content":"First"}])
        );
        assert_eq!(
            calls[1].1["messages"],
            json!([
                {"role":"user","content":"First"},
                {"role":"assistant","content":"Sample answer"},
                {"role":"user","content":"Second"}
            ])
        );
    }

    // Only the active model changes. Catalog and picker remain correct.
    fs::write(cwd.join("different-model"), b"").unwrap();
    let rejected = mgr.send_input("owner", id, "send", "Third", None).await;
    assert_model_mismatch(rejected, "model_unavailable");
    assert_eq!(fixture.calls(), 2);
    assert!(mgr.get_session(id).unwrap().resumable);
    assert_model_mismatch(mgr.resume_session("owner", id).await, "driver_start_failed");
    assert_eq!(fixture.calls(), 2);
    let events = mgr.list_events(id, 0, 100).unwrap();
    assert_eq!(
        events.iter().filter(|e| e.kind == "user_message").count(),
        2
    );
    let history = serde_json::to_string(&events).unwrap();
    assert!(!history.contains("127.0.0.1:") && !history.contains(A));
}
