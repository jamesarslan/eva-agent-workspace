//! Native stdio peers in disposable folders. No installed agent process is used.
use super::*;
use std::fs;

const ID: &str = "vp_0123456789abcdef0123456789abcdef";
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("eva vendor {}", Uuid::new_v4().simple()));
        fs::create_dir(&dir).unwrap();
        let executable = dir.join(format!("vendor fixture{}", std::env::consts::EXE_SUFFIX));
        let status =
            std::process::Command::new(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
                .current_dir(&dir)
                .arg("--edition=2021")
                .arg(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/vendor_work.rs"
                ))
                .arg("-o")
                .arg(&executable)
                .status()
                .unwrap();
        assert!(status.success());
        Self(dir)
    }
    fn setup(&self, agent: &str) -> (Arc<WorkSessionManager>, PathBuf, CreateWorkSessionRequest) {
        let root = self.0.join(agent);
        let cwd = root.join("Work sample");
        fs::create_dir_all(&cwd).unwrap();
        let db = EvaDb::open(root.join("data/eva.db")).unwrap();
        let provider = match agent {
            "claude" => "claude.ai",
            "omp" => "openai-codex",
            _ => "chatgpt",
        };
        agent_profiles::seed_test(&db, ID, agent, provider, "sample");
        let trust = if agent == "freehand" {
            eva_worklevel::set(
                &db.data_dir(),
                WorkLevel::Turbo,
                eva_worklevel::SetFrom::Computer,
            )
            .unwrap();
            let home = eva_plugins::profiles::profile_dir(&db.data_dir(), ID, false).unwrap();
            let saved = home.join("sessions/20250312-102500-abc012");
            fs::create_dir_all(&saved).unwrap();
            let config = json!({"auth":"auto","api_key_env":"OPENAI_API_KEY","provider":"openai-responses",
                "api_base":"https://api.openai.com/v1","workdir":cwd.canonicalize().unwrap()});
            fs::write(
                saved.join("config.json"),
                serde_json::to_vec(&config).unwrap(),
            )
            .unwrap();
            "experienced_engineer"
        } else {
            "strict"
        };
        let mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), db));
        mgr.set_test_bin(
            agent,
            self.0
                .join(format!("vendor fixture{}", std::env::consts::EXE_SUFFIX)),
        );
        let req = CreateWorkSessionRequest {
            cwd: Some(cwd.display().to_string()),
            harness: Some(agent.to_owned()),
            model_connection: Some(ID.into()),
            preset: Some("default".into()),
            trust_mode: Some(trust.into()),
            prompt: Some("First".into()),
            ..Default::default()
        };
        (mgr, cwd, req)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
async fn until(mut done: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(12), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("fixture did not finish")
}
async fn replies(m: &WorkSessionManager, id: &str, n: usize) {
    until(|| {
        let row = m.get_session(id).unwrap();
        assert!(row.live, "{} stopped: {:?}", row.harness, row.last_error);
        row.status == "idle"
            && m.list_events(id, 0, 100)
                .unwrap()
                .iter()
                .filter(|e| e.kind == "assistant_text" && e.payload["text"] == "Reply")
                .count()
                == n
    })
    .await
}
fn change(m: &WorkSessionManager) {
    let dir = eva_plugins::profiles::profile_dir(&m.db.data_dir(), ID, false).unwrap();
    fs::write(dir.join("changed"), b"").unwrap();
}
async fn released(m: &WorkSessionManager) {
    until(|| !agent_profiles::in_use(&m.db, ID)).await;
}

#[tokio::test]
async fn named_work_binds_every_turn_resumes_same_session_and_releases_leases() {
    let scratch = Scratch::new();
    for agent in ["codex", "claude", "omp", "freehand"] {
        if agent == "freehand" && !cfg!(unix) {
            continue;
        }
        let (m, cwd, req) = scratch.setup(agent);
        let first = m.create_session("owner", req).await.unwrap();
        let id = &first.id;
        let retained = m.get_live(id).unwrap();
        assert!(retained.bridge.get().is_none());
        assert!(agent_profiles::in_use(&m.db, ID));
        replies(&m, id, 1).await;
        let sid = fs::read_to_string(cwd.join("seen")).unwrap();
        assert_eq!(
            m.get_session(id).unwrap().harness_session_id.as_deref(),
            Some(sid.as_str())
        );
        m.send_input("owner", id, "send", "Next", Some("next"))
            .await
            .unwrap();
        replies(&m, id, 2).await;
        m.simulate_daemon_stop().await;
        released(&m).await;
        assert_eq!(recover_interrupted(&m.db).unwrap(), 1);
        assert!(m.get_session(id).unwrap().resumable);
        let row = m.resume_session("owner", id).await.unwrap();
        assert_eq!(row.harness_session_id.as_deref(), Some(sid.as_str()));
        assert_eq!(row.model_connection, ID);
        assert_eq!(row.trust_mode, first.trust_mode);
        assert!(agent_profiles::in_use(&m.db, ID));
        m.send_input("owner", id, "send", "Again", None)
            .await
            .unwrap();
        replies(&m, id, 3).await;
        let live = m.get_live(id).unwrap();
        m.end_session("owner", id).await.unwrap();
        released(&m).await;
        drop((retained, live));
    }
}

#[tokio::test]
async fn changed_account_or_provider_stops_before_prompt_without_fallback() {
    let scratch = Scratch::new();
    for agent in ["codex", "claude", "omp", "freehand"] {
        if agent == "freehand" && !cfg!(unix) {
            continue;
        }
        let (m, cwd, req) = scratch.setup(agent);
        let row = m.create_session("owner", req).await.unwrap();
        let id = &row.id;
        replies(&m, id, 1).await;
        if agent == "omp" {
            fs::write(cwd.join("changed-provider"), b"").unwrap()
        } else {
            change(&m)
        }
        assert!(
            matches!(m.send_input("owner",id,"send","Second",None).await,
            Err(WorkSessionError::Conflict{code,..}) if code=="model_unavailable")
        );
        released(&m).await;
        assert_eq!(m.get_session(id).unwrap().status, "failed");
        assert!(m.resume_session("owner", id).await.is_err());
        released(&m).await;
        let events = m.list_events(id, 0, 100).unwrap();
        assert_eq!(
            events.iter().filter(|e| e.kind == "user_message").count(),
            1
        );
        assert!(!serde_json::to_string(&events)
            .unwrap()
            .contains("synthetic diagnostic"));
    }
}

#[tokio::test]
async fn queued_work_rechecks_account_before_dispatch() {
    let scratch = Scratch::new();
    let (m, cwd, mut req) = scratch.setup("codex");
    req.prompt = Some("Hold".into());
    let row = m.create_session("owner", req).await.unwrap();
    let id = &row.id;
    until(|| cwd.join("busy").exists()).await;
    m.send_input("owner", id, "queue", "Second", None)
        .await
        .unwrap();
    change(&m);
    fs::write(cwd.join("release"), b"").unwrap();
    released(&m).await;
    assert_eq!(m.get_session(id).unwrap().status, "failed");
    assert_eq!(
        m.list_events(id, 0, 100)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "assistant_text")
            .count(),
        1
    );
}

#[tokio::test]
async fn named_work_refuses_mismatched_conversation_on_resume() {
    let scratch = Scratch::new();
    for agent in ["codex", "claude", "freehand"] {
        if agent == "freehand" && !cfg!(unix) {
            continue;
        }
        let (m, cwd, req) = scratch.setup(agent);
        let row = m.create_session("owner", req).await.unwrap();
        let id = &row.id;
        replies(&m, id, 1).await;
        m.simulate_daemon_stop().await;
        released(&m).await;
        assert_eq!(recover_interrupted(&m.db).unwrap(), 1);
        let saved = m.get_session(id).unwrap().harness_session_id;
        fs::write(cwd.join("other-session"), b"").unwrap();
        if agent == "freehand" {
            assert!(m.resume_session("owner", id).await.is_err());
        } else {
            m.send_input("owner", id, "send", "Second", None)
                .await
                .unwrap();
        }
        released(&m).await;
        let final_row = m.get_session(id).unwrap();
        assert_eq!(final_row.status, "failed");
        assert_eq!(final_row.harness_session_id, saved);
        let events = m.list_events(id, 0, 100).unwrap();
        assert_eq!(
            events.iter().filter(|e| e.kind == "assistant_text").count(),
            1
        );
        assert!(!serde_json::to_string(&events)
            .unwrap()
            .contains("synthetic diagnostic"));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn freehand_saved_route_checked_before_prompt_and_resume() {
    let scratch = Scratch::new();
    let (m, cwd, req) = scratch.setup("freehand");
    let row = m.create_session("owner", req).await.unwrap();
    let id = &row.id;
    replies(&m, id, 1).await;
    let home = eva_plugins::profiles::profile_dir(&m.db.data_dir(), ID, false).unwrap();
    let sid = row.harness_session_id.unwrap();
    let file = home.join("sessions").join(&sid).join("config.json");
    verify_freehand_route(&home, &cwd, &sid).unwrap();
    assert!(verify_freehand_route(&home, &cwd, "non-session").is_err());
    let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    for (field, value) in [
        ("workdir", json!("different")),
        ("api_key_env", json!("DIFFERENT")),
        ("auth", json!("api_key")),
        ("gateway", json!({})),
        ("provider", json!("openai-chat")),
        ("api_base", json!("https://example.invalid/v1")),
    ] {
        let mut cfg = saved.clone();
        cfg[field] = value;
        fs::write(&file, serde_json::to_vec(&cfg).unwrap()).unwrap();
        assert!(verify_freehand_route(&home, &cwd, &sid).is_err());
    }
    assert!(
        matches!(m.send_input("owner",id,"send","Second",None).await,Err(WorkSessionError::Conflict{code,..}) if code=="model_unavailable")
    );
    released(&m).await;
    assert_eq!(m.get_session(id).unwrap().status, "failed");
    assert!(m.resume_session("owner", id).await.is_err());
    assert_eq!(
        m.list_events(id, 0, 100)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "assistant_text")
            .count(),
        1
    );
    fs::remove_file(&file).unwrap();
    fs::write(home.join("saved"), serde_json::to_vec(&saved).unwrap()).unwrap();
    std::os::unix::fs::symlink(home.join("saved"), file).unwrap();
    assert!(verify_freehand_route(&home, &cwd, &sid).is_err());
}

#[tokio::test]
async fn incompatible_account_launch_has_no_side_effects_or_default_agent() {
    let scratch = Scratch::new();
    let (m, _, req) = scratch.setup("codex");
    for field in ["harness", "advisor", "preset", "slash", "resume", "other"] {
        let mut bad = req.clone();
        match field {
            "harness" => bad.harness = Some("claude".into()),
            "advisor" => bad.advisor = Some(true),
            "preset" => bad.preset = Some("other".into()),
            "slash" => bad.prompt = Some("/model".into()),
            "resume" => bad.resume_session_id = Some(Uuid::new_v4().to_string()),
            _ => bad.model_connection = Some("vp_1123456789abcdef0123456789abcdef".into()),
        }
        assert!(m.create_session("owner", bad).await.is_err());
        assert!(!agent_profiles::in_use(&m.db, ID));
        assert!(m.list_sessions(10).unwrap().is_empty());
    }
}

#[tokio::test]
async fn interrupt_during_native_preflight_never_enqueues_the_pending_message() {
    let scratch = Scratch::new();
    let (m, _, req) = scratch.setup("claude");
    let row = m.create_session("owner", req).await.unwrap();
    let id = &row.id;
    replies(&m, id, 1).await;
    let home = eva_plugins::profiles::profile_dir(&m.db.data_dir(), ID, false).unwrap();
    let live = m.get_live(id).unwrap();
    let before = live.vendor.ticket();
    fs::write(home.join("pause"), b"").unwrap();
    let (result, stop, _) = tokio::join!(
        m.send_input("owner", id, "send", "Second", None),
        async {
            until(|| home.join("checking").exists()).await;
            m.interrupt("owner", id).await
        },
        async {
            until(|| live.vendor.ticket() != before).await;
            fs::remove_file(home.join("pause")).unwrap();
        },
    );
    assert!(matches!(result,Err(WorkSessionError::Conflict{code,..}) if code=="input_cancelled"));
    assert_eq!(stop.unwrap().status, "idle");
    assert_eq!(
        m.list_events(id, 0, 100)
            .unwrap()
            .iter()
            .filter(|e| e.kind == "user_message")
            .count(),
        1
    );
    m.send_input("owner", id, "send", "Third", None)
        .await
        .unwrap();
    replies(&m, id, 2).await;
    m.end_session("owner", id).await.unwrap();
    released(&m).await;
}

#[tokio::test]
async fn named_cli_incomplete_turn_never_claims_success_or_echoes_diagnostics() {
    let scratch = Scratch::new();
    for agent in ["codex", "claude"] {
        let (m, _, mut req) = scratch.setup(agent);
        req.prompt = Some("Incomplete".into());
        let row = m.create_session("owner", req).await.unwrap();
        released(&m).await;
        assert_eq!(m.get_session(&row.id).unwrap().status, "failed");
        let events = m.list_events(&row.id, 0, 100).unwrap();
        assert!(!events
            .iter()
            .any(|e| e.kind == "turn_end" && e.payload["status"] == "completed"));
        assert!(!serde_json::to_string(&events)
            .unwrap()
            .contains("synthetic diagnostic"));
    }
}
