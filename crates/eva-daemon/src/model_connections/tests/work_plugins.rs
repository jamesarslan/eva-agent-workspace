//! Two isolated native children by default. An explicit local OMP binary
//! can run the same session against our in-memory model and disposable MCP.
use super::{
    portable, projects, work_sessions, CreateWorkSessionRequest, Fixture, Scratch,
    WorkSessionManager, A, MODEL,
};
use eva_plugins::{Harness, MemoryVault, PluginStore};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

mod full;

pub(super) const NAME: &str = "eva_kubernetes_1__list_pods";

struct Lab {
    mgr: Arc<WorkSessionManager>,
    model: Arc<Fixture>,
    store: PluginStore<MemoryVault>,
    project: String,
    folder: PathBuf,
    account: String,
    connection: String,
    _scratch: Scratch,
}

impl Lab {
    fn new() -> Self {
        let scratch = Scratch::new();
        let (accounts, model) = scratch.accounts(11);
        let db = accounts.db.clone();
        let folder = scratch.0.join("Work project");
        fs::create_dir(&folder).unwrap();
        let projects::AddOutcome::Added(project) =
            projects::add_project(&db, &folder, Some("Work")).unwrap()
        else {
            panic!()
        };
        let connection = accounts
            .save(accounts.target("First", "").unwrap(), A)
            .unwrap();
        let store = PluginStore::with_default_catalog(db.data_dir(), MemoryVault::new()).unwrap();
        let account = store
            .save_unassigned_account(
                "kubernetes",
                "Private fixture",
                &Default::default(),
                &Default::default(),
            )
            .unwrap()
            .id;
        fs::write(db.data_dir().join("test-account"), &account).unwrap();
        store
            .set_allowed_tools(&account, &["list_pods", "delete_pod"])
            .unwrap();
        let mut manager = WorkSessionManager::new(accounts.cfg.clone(), db);
        manager.accounts = accounts;
        Self {
            mgr: Arc::new(manager),
            model,
            store,
            project: project.id,
            folder,
            account,
            connection,
            _scratch: scratch,
        }
    }

    fn share(&self) {
        self.store
            .set_enabled(
                &self.account,
                Some(Harness::Omp),
                Some(&self.folder),
                true,
                false,
            )
            .unwrap();
        self.store
            .set_omp_chat_tools(&self.account, &["list_pods".into()])
            .unwrap();
    }

    fn drivers(&self, installed: bool) {
        let peer = portable::compile_omp(&self._scratch);
        let binary = |key| {
            if installed {
                std::env::var_os(key)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| peer.clone())
            } else {
                peer.clone()
            }
        };
        self.mgr
            .set_test_bin("omp", binary("EVA_TEST_WORK_OMP_BIN"));
        self.mgr
            .set_test_bin("eva", binary("EVA_TEST_WORK_MCP_FIXTURE"));
    }

    fn body(&self) -> Value {
        json!({"project_id":self.project,"harness":"omp","model_connection":self.connection,
            "trust_mode":"strict","omp_plugins":[{"account_id":self.account,"tools":["list_pods"]}]})
    }

    fn request(&self) -> CreateWorkSessionRequest {
        serde_json::from_value(self.body()).unwrap()
    }

    fn calls(&self) -> usize {
        fs::read_to_string(self.mgr.db.data_dir().join("fixture-calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    async fn wait_for_fixture(&self, id: &str, marker: &str) {
        let path = self.mgr.db.data_dir().join(marker);
        let ready = tokio::time::timeout(Duration::from_secs(20), async {
            while !path.is_file() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        if ready.await.is_err() {
            let _ = self.mgr.end_session("owner", id).await;
            panic!("The MCP fixture did not report {marker}");
        }
    }

    async fn pending(&self, id: &str) -> work_sessions::PendingApproval {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let current = self.mgr.get_session(id).unwrap();
                assert!(current.live, "{:?}", current.last_error);
                if let Some(item) = self
                    .mgr
                    .get_live(id)
                    .unwrap()
                    .snapshot_details()
                    .0
                    .into_iter()
                    .next()
                {
                    return item;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("OMP failed to request a tool approval")
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pinned_omp_host_uses_only_the_selected_tool_and_revokes_it_live() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(true);
    let mgr = &lab.mgr;
    let session = mgr.create_session("owner", lab.request()).await.unwrap();
    let id = &session.id;
    assert_eq!(session.model_connection, lab.connection);
    assert_eq!(lab.calls(), 0);
    mgr.send_input("owner", id, "send", "First", None)
        .await
        .unwrap();
    let dialog = lab.pending(id).await;
    assert_eq!(dialog.tool_name, NAME);
    assert_eq!(dialog.session_allow_key.as_deref(), Some("tool"));
    assert!(dialog.summary.contains("Private fixture"));
    mgr.decide_approval("owner", id, &dialog.request_id, "deny")
        .await
        .unwrap();
    portable::wait_for_replies(mgr, id, 1).await;
    assert_eq!(lab.calls(), 0);
    mgr.send_input("owner", id, "send", "Second", None)
        .await
        .unwrap();
    let dialog = lab.pending(id).await;
    mgr.decide_approval("owner", id, &dialog.request_id, "allow_session")
        .await
        .unwrap();
    portable::wait_for_replies(mgr, id, 2).await;
    assert_eq!(lab.calls(), 1);
    mgr.send_input("owner", id, "send", "Third", None)
        .await
        .unwrap();
    portable::wait_for_replies(mgr, id, 3).await;
    assert_eq!(lab.calls(), 2);
    assert!(mgr.list_needs_you().is_empty());
    mgr.send_input("other", id, "send", "Fourth", None)
        .await
        .unwrap();
    let one = lab.pending(id).await;
    assert!(one.session_allow_key.is_none());
    assert!(mgr
        .decide_approval("other", id, &one.request_id, "allow_session")
        .await
        .is_err());
    let events = mgr.list_events(id, 0, 500).unwrap();
    let launch = events
        .iter()
        .find(|e| e.kind == "status" && e.payload["state"] == "omp_plugins")
        .expect("recorded OMP tool launch");
    assert_eq!(launch.payload["tools"], json!([NAME]));
    assert_eq!(launch.payload["labels"], json!(["Private fixture"]));
    assert!(!launch.payload.to_string().contains(&lab.account));
    let log = json!(events).to_string();
    assert!(!log.contains("disposable-pod-result") && !log.contains("host_tool_call"));
    assert!(!log.contains("report_issue") && !log.contains("delete_pod"));
    if std::env::var_os("EVA_TEST_WORK_OMP_BIN").is_some() {
        let requests = lab.model.calls.lock().unwrap();
        assert_eq!(requests.len(), 7);
        for (key, body) in requests.iter() {
            assert!(key == A && body["model"] == MODEL && body["stream"] == true);
            let mut names = body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["function"]["name"].as_str().unwrap())
                .collect::<Vec<_>>();
            names.sort_unstable();
            assert_eq!(names, ["edit", NAME, "read", "write"]);
            assert!(!body.to_string().contains(&lab.account));
        }
        assert!(requests[3].1["messages"]
            .to_string()
            .contains("disposable-pod-result"));
        eprintln!("Verified {} pinned streaming requests, four exact tools, two authorized calls and a separate second owner.",requests.len());
    }
    lab.store.set_omp_chat_tools(&lab.account, &[]).unwrap();
    assert!(mgr
        .decide_approval("other", id, &one.request_id, "allow")
        .await
        .is_err());
    assert_eq!(lab.calls(), 2);
    assert!(mgr
        .send_input("other", id, "send", "Revoked", None)
        .await
        .is_err());
    assert_eq!(lab.calls(), 2);
    mgr.end_session("owner", id).await.unwrap();
}

#[tokio::test]
async fn saved_work_tools_still_require_current_folder_and_tool_grants() {
    let lab = Lab::new();
    let save = |expected: &str, choices: Value| {
        lab.mgr.save_omp_choices("owner", serde_json::from_value(json!({
            "project_id":lab.project,"choices":choices,"expected":expected
        })).unwrap())
    };
    let choices = lab.body()["omp_plugins"].clone();
    assert!(save("", choices.clone()).is_err());
    lab.share();
    assert!(save("", json!([{"account_id":lab.account,"tools":["delete_pod"]}])).is_err());
    let result = save("", choices.clone()).unwrap();
    let revision = result["revision"].as_str().unwrap();
    assert!(!revision.is_empty());
    let view = lab.mgr.omp_plugin_choices(&lab.project);
    assert_eq!(view["saved"], choices);
    assert_eq!(view["revision"], revision);
    assert!(save("", json!([])).is_err());
    lab.store.set_omp_chat_tools(&lab.account, &[]).unwrap();
    assert!(lab.mgr.omp_plugin_choices(&lab.project)["saved"].is_null());
    assert!(save(revision, choices).is_err());
    assert_eq!(save(revision, json!([])).unwrap()["revision"], "");
    assert!(lab.mgr.omp_plugin_choices(&lab.project)["revision"].is_null());
    assert_eq!(lab.calls(), 0);
    assert_eq!(lab.model.calls(), 0);
}

#[tokio::test]
async fn plugin_picker_and_launch_require_every_permission_and_an_explicit_profile() {
    let lab = Lab::new();
    let mgr = &lab.mgr;
    let empty = |id: &str| assert_eq!(mgr.omp_plugin_choices(id)["accounts"], json!([]));
    empty(&lab.project);
    lab.store
        .set_omp_chat_tools(&lab.account, &["list_pods".into()])
        .unwrap();
    // Chat on its own does not authorize Work.
    empty(&lab.project);
    lab.store
        .set_harness_enabled(&lab.account, Harness::Omp, true)
        .unwrap();
    empty(&lab.project);
    lab.share();
    assert_eq!(
        mgr.omp_plugin_choices(&lab.project),
        json!({"accounts":[{"id":lab.account,"service":"kubernetes","label":"Private fixture","read_only":true,"tools":["list_pods"]}]})
    );
    empty("Work"); // A project name is not an immutable id.
    let other = lab._scratch.0.join("other");
    fs::create_dir(&other).unwrap();
    let projects::AddOutcome::Added(other) = projects::add_project(&mgr.db, &other, None).unwrap()
    else {
        panic!()
    };
    empty(&other.id);

    let changes = [
        ("harness", Value::Null),
        ("harness", json!("freehand")),
        ("harness", json!("eva")),
        ("model_connection", Value::Null),
        ("model_connection", json!("")),
        ("model_connection", json!(format!("vp_{}", "1".repeat(32)))),
        ("project_id", json!(other.id)),
        ("preset", json!("production")),
        ("worktree", json!(true)),
        ("advisor", json!(true)),
        ("resume_session_id", json!("external")),
        (
            "omp_plugins",
            json!([{"account_id":"kubernetes","tools":["list_pods"]}]),
        ),
        (
            "omp_plugins",
            json!([{"account_id":lab.account,"tools":[]}]),
        ),
        (
            "omp_plugins",
            json!([{"account_id":lab.account,"tools":["*"]}]),
        ),
        (
            "omp_plugins",
            json!([{"account_id":lab.account,"tools":["delete_pod"]}]),
        ),
        (
            "omp_plugins",
            json!([{"account_id":lab.account,"tools":["list_pods","list_pods"]}]),
        ),
        (
            "omp_plugins",
            json!([{"account_id":lab.account,"tools":["list_pods"]},{"account_id":lab.account,"tools":["list_pods"]}]),
        ),
    ];
    for (field, bad) in changes {
        let mut data = lab.body();
        data[field] = bad;
        let err = mgr
            .create_session("owner", serde_json::from_value(data).unwrap())
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                work_sessions::WorkSessionError::BadRequest {
                    code: "omp_plugins_unavailable",
                    ..
                }
            ),
            "{field}: {err:?}"
        );
    }
    let reject = || mgr.create_session("owner", lab.request());
    let mut folder_only = lab.request();
    folder_only.project_id = None;
    folder_only.cwd = Some(lab.folder.to_string_lossy().to_string());
    assert!(mgr.create_session("owner", folder_only).await.is_err());
    lab.store.set_omp_chat_tools(&lab.account, &[]).unwrap();
    lab.store
        .set_pi_chat_tools(&lab.account, &["list_pods".into()])
        .unwrap();
    empty(&lab.project);
    assert!(reject().await.is_err());
    lab.share();
    lab.store
        .set_harness_enabled(&lab.account, Harness::Omp, false)
        .unwrap();
    empty(&lab.project);
    assert!(reject().await.is_err());
    lab.share();
    let mut agent = mgr.db.get_dot("eva").unwrap().unwrap();
    agent.enabled = false;
    mgr.db.upsert_dot(&agent).unwrap();
    empty(&lab.project);
    assert!(reject().await.is_err());
    agent.enabled = true;
    mgr.db.upsert_dot(&agent).unwrap();
    mgr.accounts
        .cfg
        .harness_choice
        .set(crate::config::HarnessRuntimeChoice {
            chat_mode: Some("plan".into()),
            ..Default::default()
        });
    empty(&lab.project);
    assert!(reject().await.is_err());
    mgr.accounts.cfg.harness_choice.set(Default::default());
    for permitted in [vec![], vec!["some-other-account".to_owned()]] {
        let mut cfg = crate::config::EvaConfig::default();
        cfg.agents.entry("eva".into()).or_default().plugins = Some(permitted);
        let restricted = Arc::new(WorkSessionManager::new(Arc::new(cfg), mgr.db.clone()));
        assert_eq!(
            restricted.omp_plugin_choices(&lab.project)["accounts"],
            json!([])
        );
        assert!(restricted
            .create_session("owner", lab.request())
            .await
            .is_err());
    }
    projects::update_project_with_sandbox(&mgr.db, &lab.project, None, None, Some(true)).unwrap();
    empty(&lab.project);
    assert!(reject().await.is_err());
    assert!(mgr.list_sessions(100).unwrap().is_empty());
    assert_eq!(lab.model.calls(), 0);
    assert_eq!(lab.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_requires_an_exact_ack_and_respects_read_only_tools() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    lab.store
        .set_omp_chat_tools(&lab.account, &["delete_pod".into()])
        .unwrap();
    let mut data = lab.body();
    data["omp_plugins"][0]["tools"] = json!(["delete_pod"]);
    assert!(mgr
        .create_session("owner", serde_json::from_value(data).unwrap())
        .await
        .is_err());
    lab.share();
    fs::write(lab.folder.join("extra-tool"), "").unwrap();
    let err = mgr
        .create_session("owner", lab.request())
        .await
        .unwrap_err();
    assert!(
        matches!(err,work_sessions::WorkSessionError::Conflict { code:"driver_start_failed", message } if message.contains("did not accept the selected plugin tools"))
    );
    assert_eq!(lab.model.calls(), 0);
    assert_eq!(lab.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plugin_call_that_does_not_match_is_refused_and_the_session_goes_on() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    let id = mgr.create_session("owner", lab.request()).await.unwrap().id;
    // No approval at all, another call's approval, and other arguments than approved.
    for (n, marker) in ["unapproved", "unmatched", "changed-args"].into_iter().enumerate() {
        let path = lab.folder.join(marker);
        fs::write(&path, "").unwrap();
        mgr.send_input("owner", &id, "send", "First", None)
            .await
            .unwrap();
        if marker == "changed-args" {
            let item = lab.pending(&id).await;
            mgr.decide_approval("owner", &id, &item.request_id, "allow")
                .await
                .unwrap();
        }
        portable::wait_for_replies(mgr, &id, n + 1).await;
        assert_eq!(lab.calls(), 0, "{marker}");
        assert!(mgr.get_session(&id).unwrap().live, "{marker}");
        assert!(mgr.list_needs_you().is_empty());
        let notices = mgr
            .list_events(&id, 0, 500)
            .unwrap()
            .iter()
            .filter(|e| {
                e.payload["text"]
                    .as_str()
                    .is_some_and(|t| t.contains("could not match"))
            })
            .count();
        assert_eq!(notices, n + 1, "{marker}");
        fs::remove_file(path).unwrap();
    }
    mgr.send_input("owner", &id, "send", "Second", None)
        .await
        .unwrap();
    let item = lab.pending(&id).await;
    mgr.decide_approval("owner", &id, &item.request_id, "allow")
        .await
        .unwrap();
    portable::wait_for_replies(mgr, &id, 4).await;
    assert_eq!(lab.calls(), 1);
    mgr.end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plugin_tools_work_with_the_frames_of_omp_19_8_6_and_19_8_7() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    for (n, newer) in [false, true].into_iter().enumerate() {
        if newer {
            fs::write(lab.folder.join("omp-19.8.7"), "").unwrap();
        }
        let id = mgr.create_session("owner", lab.request()).await.unwrap().id;
        mgr.send_input("owner", &id, "send", "First", None)
            .await
            .unwrap();
        let item = lab.pending(&id).await;
        assert_eq!(item.tool_name, NAME);
        assert_eq!(item.detail, "Arguments:\n{\n  \"namespace\": \"default\"\n}");
        mgr.decide_approval("owner", &id, &item.request_id, "allow")
            .await
            .unwrap();
        portable::wait_for_replies(mgr, &id, 1).await;
        assert_eq!(lab.calls(), n + 1);
        let events = mgr.list_events(&id, 0, 500).unwrap();
        assert_eq!(events.iter().any(|e| e.kind == "todo_update"), newer);
        mgr.end_session("owner", &id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interrupt_drops_the_pending_reply_and_fresh_launch_does_not_inherit_grants() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    let id = mgr.create_session("owner", lab.request()).await.unwrap().id;
    let delay = mgr.db.data_dir().join("defer");
    fs::write(&delay, "").unwrap();
    mgr.send_input("owner", &id, "send", "First", None)
        .await
        .unwrap();
    let item = lab.pending(&id).await;
    mgr.decide_approval("owner", &id, &item.request_id, "allow")
        .await
        .unwrap();
    lab.wait_for_fixture(&id, "fixture-calls").await;
    mgr.interrupt("owner", &id).await.unwrap();
    portable::wait_for_replies(mgr, &id, 1).await;
    lab.wait_for_fixture(&id, "fixture-cancelled").await;
    fs::remove_file(delay).unwrap();
    assert_eq!(lab.calls(), 1);
    // The next call must receive its own reply, even when the previous
    // response is already queued on the same MCP connection.
    mgr.send_input("owner", &id, "send", "Second", None)
        .await
        .unwrap();
    let item = lab.pending(&id).await;
    mgr.decide_approval("owner", &id, &item.request_id, "allow")
        .await
        .unwrap();
    portable::wait_for_replies(mgr, &id, 2).await;
    assert_eq!(lab.calls(), 2);
    let events = mgr.list_events(&id, 0, 100).unwrap();
    let outcomes: Vec<_> = events
        .iter()
        .filter(|e| e.kind == "tool_end")
        .map(|e| e.payload["is_error"].as_bool().unwrap())
        .collect();
    assert_eq!(outcomes, [true, false]);
    let history = json!(events).to_string();
    assert!(!history.contains("late-cancelled-result"));
    assert!(!history.contains("disposable-pod-result"));
    mgr.end_session("owner", &id).await.unwrap();

    let other = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                project_id: Some(lab.project.clone()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(other.model_connection, lab.connection);
    assert!(!mgr
        .list_events(&other.id, 0, 100)
        .unwrap()
        .iter()
        .any(|e| e.payload["state"] == "omp_plugins"));
    assert_eq!(lab.calls(), 2);
    mgr.end_session("owner", &other.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owner_only_picker_exposes_approved_names_without_contacting_a_plugin() {
    let lab = Lab::new();
    lab.share();
    let mut cfg = crate::config::EvaConfig::default();
    cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let app = crate::work_sessions_api::routes::<()>(Arc::new(cfg), lab.mgr.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/api/local/work-sessions/omp-plugins?project_id={}",
        listener.local_addr().unwrap(),
        lab.project
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let view = tokio::task::spawn_blocking(move || {
        let client = ureq::AgentBuilder::new()
            .try_proxy_from_env(false)
            .timeout(Duration::from_secs(60))
            .build();
        assert!(matches!(
            client.get(&url).call(),
            Err(ureq::Error::Status(403, _))
        ));
        client
            .get(&url)
            .set("cf-access-authenticated-user-email", "owner@example.com")
            .call()
            .unwrap()
            .into_json::<Value>()
            .unwrap()
    })
    .await
    .unwrap();
    server.abort();
    assert_eq!(view, lab.mgr.omp_plugin_choices(&lab.project));
    assert_eq!(lab.calls(), 0);
    assert_eq!(lab.model.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn omp_work_relay_refuses_unselected_tools_and_tool_choice_before_provider() {
    let lab = Lab::new();
    let forbidden = json!({"type":"function","function":{"name":"report_issue","parameters":{"type":"object"}}});
    let read = json!({"type":"function","function":{"name":"read"}});
    for (field, extra) in [
        ("tools", json!([forbidden])),
        ("tool_choice", forbidden),
        ("tools", json!([read, read])),
    ] {
        let bridge = super::Bridge::start(
            lab.mgr.accounts.clone(),
            &lab.connection,
            "ws_1001001001",
            super::HarnessKind::Omp,
        )
        .await
        .unwrap();
        bridge.pin_omp_work(None).unwrap();
        bridge.enable().unwrap();
        let mut body = super::message();
        body[field] = extra;
        assert_eq!(
            super::post_model(&format!("{}/chat/completions", bridge.base), body)
                .await
                .0,
            400
        );
    }
    assert_eq!(lab.model.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preset_tools_require_the_reviewed_model_and_recheck_it_during_approval() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    let mut launch = lab.body();
    launch["model_connection"] = json!("");
    launch["preset"] = json!("review");
    let request = |payload: &Value| serde_json::from_value(payload.clone()).unwrap();
    for wrong in [Value::Null, json!(""), json!("other/basic"), json!("openai-codex/wrong")] {
        launch["omp_tool_model"] = wrong;
        assert!(mgr.create_session("owner", request(&launch)).await.is_err());
    }
    assert!(mgr.list_sessions(10).unwrap().is_empty());
    let pin = "openai-codex/basic";
    launch["omp_tool_model"] = json!(pin);
    let id = mgr.create_session("owner", request(&launch)).await.unwrap().id;
    let choices = mgr.session_model("owner", &id, None).await.unwrap();
    assert_eq!(choices["tools_pinned"], true);
    assert_eq!(choices["models"], json!([pin]));
    assert!(mgr.session_model("owner", &id, Some((pin, "openrouter/demo/new:free"))).await.is_err());
    assert!(mgr.send_input("owner", &id, "send", "/model other/basic", None).await.is_err());
    for (n, decision, calls) in [(1, "deny", 0), (2, "allow", 1)] {
        mgr.send_input("owner", &id, "send", "Inspect", None).await.unwrap();
        let dialog = lab.pending(&id).await;
        assert_eq!(dialog.tool_name, NAME);
        mgr.decide_approval("owner", &id, &dialog.request_id, decision).await.unwrap();
        portable::wait_for_replies(mgr, &id, n).await;
        assert_eq!(lab.calls(), calls);
    }
    mgr.send_input("owner", &id, "send", "Again", None).await.unwrap();
    let item = lab.pending(&id).await;
    fs::write(lab.folder.join("different-model"), "").unwrap();
    assert!(matches!(
        mgr.decide_approval("owner", &id, &item.request_id, "allow").await,
        Err(work_sessions::WorkSessionError::Conflict { code: "omp_plugins_unavailable", .. })
    ));
    portable::wait_for_replies(mgr, &id, 3).await;
    assert_eq!(lab.calls(), 1);
    assert_eq!(lab.model.calls(), 0);
    assert!(mgr.send_input("owner", &id, "send", "WrongModel", None).await.is_err());
    assert!(mgr.list_events(&id, 0, 100).unwrap().iter().all(|e| e.payload["message"] != "WrongModel"));
    mgr.end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn changed_model_while_approval_is_pending_prevents_dispatch() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    let id = mgr.create_session("owner", lab.request()).await.unwrap().id;
    mgr.send_input("owner", &id, "send", "First", None)
        .await
        .unwrap();
    let item = lab.pending(&id).await;
    mgr.accounts
        .save(mgr.accounts.target("", &lab.connection).unwrap(), super::B)
        .unwrap();
    // The pending call is denied in place. The peer can finish its turn,
    // so waiting for it to exit would test a scheduling accident.
    assert!(matches!(
        mgr.decide_approval("owner", &id, &item.request_id, "allow")
            .await,
        Err(work_sessions::WorkSessionError::Conflict {
            code: "omp_plugins_unavailable",
            ..
        })
    ));
    portable::wait_for_replies(mgr, &id, 1).await;
    assert!(mgr.list_needs_you().is_empty());
    assert!(mgr.list_events(&id, 0, 100).unwrap().iter().any(|e| {
        e.kind == "status"
            && e.payload["state"] == "approval_decided"
            && e.payload["request_id"] == item.request_id
            && e.payload["decision"] == "deny"
    }));
    assert_eq!(lab.calls(), 0);
    assert_eq!(lab.model.calls(), 0);
    mgr.end_session("owner", &id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_omp_access_reports_a_specific_stop_and_keeps_the_draft_out_of_history() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    let session = mgr.create_session("owner", lab.request()).await.unwrap();
    lab.store.set_omp_chat_tools(&lab.account, &[]).unwrap();
    assert!(matches!(
        mgr.send_input("owner", &session.id, "send", "Private draft", None)
            .await,
        Err(work_sessions::WorkSessionError::Conflict {
            code: "omp_plugins_unavailable",
            ..
        })
    ));
    let events = mgr.list_events(&session.id, 0, 100).unwrap();
    assert!(events.iter().any(|e| e.kind == "session_status"
        && e.payload["status"] == "failed"
        && e.payload["last_error_code"] == "omp_plugins_unavailable"));
    assert!(!events.iter().any(|e| e.kind == "user_message"));
    let resumed = mgr.resume_session("owner", &session.id).await.unwrap();
    assert_eq!(resumed.last_error, None);
    assert_eq!(resumed.model_connection, session.model_connection);
    assert_eq!(lab.calls(), 0);
    assert_eq!(lab.model.calls(), 0);
    mgr.end_session("owner", &session.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_host_registration_is_inherited_on_resume() {
    let lab = Lab::new();
    lab.share();
    lab.drivers(false);
    let mgr = &lab.mgr;
    let session = mgr.create_session("owner", lab.request()).await.unwrap();
    mgr.simulate_daemon_stop().await;
    assert_eq!(work_sessions::recover_interrupted(mgr.db()).unwrap(), 1);
    let resumed = mgr.resume_session("owner", &session.id).await.unwrap();
    assert_eq!(resumed.harness_session_id, session.harness_session_id);
    assert_eq!(resumed.model_connection, session.model_connection);
    let count = mgr
        .list_events(&session.id, 0, 100)
        .unwrap()
        .iter()
        .filter(|e| e.payload["state"] == "omp_plugins")
        .count();
    assert_eq!(count, 1);
    mgr.end_session("owner", &session.id).await.unwrap();
    assert_eq!(lab.calls(), 0);
}
