use super::*;
use eva_factory::CommandOutput;
use std::fs;
use std::sync::mpsc;
use tempfile::TempDir;

const PATH: &str = "/api/local/factories/demo/batch";
const OWNER: &str = "owner@example.test";

// No installed worker, real folder commands, model or external account is used.
struct StandIn {
    case: &'static str,
    calls: Mutex<Vec<String>>,
    status: Mutex<Value>,
    entered: mpsc::Sender<()>,
    resume: Mutex<mpsc::Receiver<()>>,
}

impl StandIn {
    fn wait(&self) {
        self.entered.send(()).unwrap();
        self.resume
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .unwrap();
    }
}

fn output(value: Value) -> CommandOutput {
    CommandOutput {
        success: true,
        exit_code: Some(0),
        stdout: value.to_string(),
        stderr: "private process output".into(),
    }
}

impl FactoryHost for StandIn {
    fn probe_wb_run_help(&self, _: &Path) -> Result<String, FactoryError> {
        if self.case == "probe" {
            self.wait();
        }
        Ok(if self.case == "missing" { "--json --safety" } else {
            "--merge-into --protect --safety --proof-verify --reviewers --critic --negative-test --json"
        }.into())
    }

    fn run_shell_check(&self, _: &Path, _: &str) -> Result<CommandOutput, FactoryError> {
        panic!("a list must never replay baseline checks itself")
    }

    fn detect_main_branch(&self, _: &Path) -> Option<String> {
        Some("main".into())
    }

    fn run_wb(&self, _: &Path, args: &[String]) -> Result<CommandOutput, FactoryError> {
        let mut calls = self.calls.lock().unwrap();
        calls.push(format!("{} {}", args[0], args[1]));
        let n = calls.len();
        drop(calls);
        if args[0] == "status" {
            let mut status = self.status.lock().unwrap().clone();
            if self.case == "follow_up" && n == 3 {
                status["instance"]["status"] = json!("needs_input");
            }
            assert_eq!(args[1], status["instance"]["instance_id"].as_str().unwrap());
            return Ok(output(status));
        }
        assert_eq!(args[0], "run");
        assert!(args.contains(&"--json".to_owned()));
        assert!(!args.contains(&"--bg".to_owned()));
        let flag = |name: &str| {
            args.iter()
                .position(|v| v == name)
                .map(|i| &args[i + 1])
                .unwrap()
        };
        assert_eq!(flag("--safety"), "turbo");
        assert_eq!(flag("--mode"), "dark");
        assert_eq!(flag("--verify-cmd"), "synthetic-tests");
        assert_eq!(flag("--timeout"), "180");
        assert!(!flag("--protect").is_empty());
        if self.case == "running" && n == 1 {
            self.wait();
        }
        match self.case {
            "error" => return Err(FactoryError::new("hidden machine failure")),
            "invalid" => return Ok(output(json!({"ok":true}))),
            "omp_failure" => {
                return Ok(CommandOutput {
                    success: false,
                    exit_code: Some(1),
                    ..output(json!({
                        "error": "private provider message",
                        "run_id": "run-20261215-110000-feed", "status": "failed",
                        "workflow": "sdlc", "profile": "omp-preset:Review.v2"
                    }))
                })
            }
            "exit" => {
                return Ok(CommandOutput {
                    success: true,
                    exit_code: Some(1),
                    ..output(json!({}))
                })
            }
            "panic" => panic!("controlled worker interruption"),
            _ => {}
        }
        let id = format!("run-20261215-110000-{n:04}");
        let mut cp = json!({
            "run_id":id, "approved":true, "awaiting_guard_approval":false, "plan_evidence":"check=pass; state=verified; commit=none",
            "config":{"task":args[1],"workflow":"sdlc","mode":"dark","safety":"turbo","profile":"example",
                "repo_path":flag("--repo"),"verify_cmd":flag("--verify-cmd"),"timeout_secs":180},
        });
        let mut summary = json!({
            "run_id":id,"status":"completed","workflow":"sdlc","profile":"example","guardrails_clean":true,
            "delivery_state":"verified","check_outcome":"pass","diff_sha":"deadbeef","plan_preview":"private process output"
        });
        let mut started = Utc::now().timestamp_micros() as f64 / 1e6;
        match self.case {
            "question" => summary["status"] = json!("needs_input"),
            "approval" => summary["status"] = json!("awaiting_approval"),
            "failed" => summary["status"] = json!("failed"),
            "unknown" => summary["status"] = json!("maybe"),
            "guard" => summary["guardrails_clean"] = json!(false),
            "held" => cp["awaiting_guard_approval"] = json!(true),
            "stage" => summary["delivery_state"] = json!("unproven"),
            "not_run" => summary["check_outcome"] = json!("not_run"),
            "wrong_folder" => cp["config"]["repo_path"] = json!("/somewhere-else"),
            "wrong_task" => cp["config"]["task"] = json!("other work"),
            "wrong_check" => cp["config"]["verify_cmd"] = json!("other-check"),
            "wrong_id" => cp["run_id"] = json!("run-20261215-110000-ffff"),
            "old" => started -= 3600.0,
            "verified_proof" | "unproven" | "wrong_proof" | "missing_artifacts" => {
                cp["proof_report"] = json!({
                    "status":if self.case == "unproven" {"unproven"} else {"verified"},
                    "run_id":if self.case == "wrong_proof" {"another-run"} else {id.as_str()},
                    "diff_scope":{"ok":true}, "content_fingerprint":"fixture",
                    "command_checks":[{"command":flag("--verify-cmd"),"outcome":"pass","exit_code":0,"timed_out":false}],
                    "runtime_artifacts":[{"status":if self.case == "missing_artifacts" {"unavailable"} else {"captured"}}]
                });
                summary["proof_report"] = cp["proof_report"].clone();
            }
            _ => {}
        }
        *self.status.lock().unwrap() = json!({
            "instance":{"instance_id":id,"started_at":started,"status":summary["status"],
                "stage_id":"distil","diff_sha":"deadbeef","profile_id":"example","checkpoint_json":cp.to_string()},
            "guard_findings":[],
        });
        // The workbench ends with 1 when the run failed.
        let failed = summary["status"] == "failed";
        Ok(CommandOutput { success: !failed, exit_code: Some(failed.into()), ..output(summary) })
    }
}

struct Fixture {
    server: tokio::task::JoinHandle<()>,
    base: String,
    state: FactoriesState,
    host: Arc<StandIn>,
    entered: mpsc::Receiver<()>,
    resume: mpsc::Sender<()>,
    home: TempDir,
    store: FactoryStore,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn new(case: &'static str) -> Self {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("demo folder");
        fs::create_dir(&folder).unwrap();
        eva_worklevel::set(
            home.path(),
            WorkLevel::Turbo,
            eva_worklevel::SetFrom::Computer,
        )
        .unwrap();
        let store = FactoryStore::new(home.path());
        let checks = vec!["synthetic-tests".to_owned()];
        let mut trust = store.load_trust().unwrap();
        trust.record_trust(&folder, &checks, Utc::now());
        store.save_trust(&trust).unwrap();
        let mut recipe = FactoryRecipe {
            version: RECIPE_VERSION,
            name: "demo".into(),
            folder: folder.display().to_string(),
            rules_file: None,
            protected_paths: default_protected_paths(&checks, None),
            checks,
            worker: if case == "omp_failure" {
                "omp-preset:Review.v2"
            } else {
                "auto"
            }
            .into(),
            level: FactoryLevel::Autonomous,
            repair_passes: 1,
            deliver: DeliverConfig::own_branch(),
            limits: LimitsConfig {
                minutes_per_run: Some(3),
                runs_at_once: Some(2),
                runs_per_day: Some(5),
            },
            plugins: vec![],
            kits: vec![],
            stages: ExtraStages::default(),
            proof: ProofConfig::default(),
            notes: None,
            purpose: None,
            planner_model: None,
        };
        if matches!(
            case,
            "verified_proof" | "unproven" | "wrong_proof" | "missing_artifacts" | "missing_proof"
        ) {
            recipe.proof.require_artifacts = true;
        }
        store
            .save(
                &recipe,
                &mut FactoryState {
                    keep_in_folder: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let (entered_tx, entered) = mpsc::channel();
        let (resume, resume_rx) = mpsc::channel();
        let host = Arc::new(StandIn {
            case,
            calls: Mutex::default(),
            status: Mutex::default(),
            entered: entered_tx,
            resume: Mutex::new(resume_rx),
        });
        let mut cfg = EvaConfig::default();
        cfg.server.cf_access_allowed_emails = vec![OWNER.into()];
        let state = FactoriesState::with_test_seams(
            Arc::new(cfg),
            home.path().to_owned(),
            host.clone(),
            Arc::new(Instant::now),
            Duration::from_secs(300),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app: Router = routes_with_state(state.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            server,
            base,
            state,
            host,
            entered,
            resume,
            home,
            store,
        }
    }

    fn request(&self, path: &str, body: Option<Value>, who: &str, expected: u16) -> Value {
        let req = ureq::request(
            if body.is_some() { "POST" } else { "GET" },
            &format!("{}{path}", self.base),
        )
        .set("cf-access-authenticated-user-email", who)
        .timeout(Duration::from_secs(20));
        let res = match body {
            Some(v) => req.send_json(v),
            None => req.call(),
        };
        let res = match res {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("test request failed: {e}"),
        };
        let code = res.status();
        if path == PATH && code < 300 {
            assert_eq!(res.header("cache-control"), Some("no-store"));
        }
        let data: Value = res.into_json().unwrap();
        assert_eq!(code, expected, "{data}");
        for hidden in ["private process output", "hidden machine failure", ":L$$"] {
            assert!(!data.to_string().contains(hidden));
        }
        data
    }

    fn get(&self) -> Value {
        self.request(PATH, None, OWNER, 200)
    }
    fn post(&self, req: Value, code: u16) -> Value {
        self.request(PATH, Some(req), OWNER, code)
    }
    fn start(&self) -> Value {
        let view = self.get();
        json!({"action":"start","confirm":true,"tasks":["One", "Two", "Three"],
            "expected_recipe_revision":view["recipe_revision"],"expected_batch_revision":view["batch_revision"]})
    }
    fn wait(&self) {
        self.entered.recv_timeout(Duration::from_secs(20)).unwrap();
    }
    fn done(&self) -> Value {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let view = self.get();
            let status = view["batch"]["status"].as_str().unwrap();
            if !matches!(status, "running" | "stopping") {
                return view["batch"].clone();
            }
            assert!(Instant::now() < until, "timed out waiting for {view}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_worker_labels_exclude_commands_and_paths() {
    let f = Fixture::new("ok").await;
    assert_eq!(
        worker_label(&f.state, "qa/reviewer:local-v1.2").as_deref(),
        Some("qa/reviewer:local-v1.2")
    );
    for bad in [
        "",
        "-flag",
        "run private",
        "private\noutput",
        "a;cmd",
        "/private/task",
        "../profile",
        "C:/profile",
        "file://local",
        &"x".repeat(129),
    ] {
        assert!(worker_label(&f.state, bad).is_none());
    }
}

#[test]
fn phone_progress_prefers_running_lists_and_shares_only_the_exact_folder_counts() {
    let dir = TempDir::new().unwrap();
    let folder = dir.path();
    let other = folder.join("child");
    let batches = Batches::default();
    let mut list = Batch::new(
        folder.to_owned(),
        Some("Private worker".into()),
        vec!["Private task".into(), "Second".into()],
    );
    list.tasks[0].status = TaskStatus::Completed;
    batches.lock().lists.insert("Private name".into(), list);
    assert_eq!(
        batches.project_progress(&other),
        "No list since Eva started"
    );
    let mut later = Batch::new(folder.to_owned(), None, vec!["Other".into()]);
    later.finish(Status::Failed, "Private details");
    batches.lock().lists.insert("Later".into(), later);
    assert_eq!(
        batches.project_progress(folder),
        "Running · 1 of 2 verified"
    );
    batches
        .lock()
        .lists
        .get_mut("Private name")
        .unwrap()
        .finish(Status::Stopped, "Private stop");
    batches.lock().lists.get_mut("Later").unwrap().updated_at += chrono::Duration::minutes(1);
    assert_eq!(batches.project_progress(folder), "Failed · 0 of 1 verified");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reviewed_list_finishes_in_order_without_a_browser_and_never_replays() {
    let f = Fixture::new("verified_proof").await;
    let before = f.get();
    assert_eq!(before["can_start"], true);
    assert_eq!(before["work_level"], "turbo");
    assert_eq!(before["remaining_today"], 5);
    assert_eq!(before["limits"]["minutes_per_run"], 3);
    assert!(before["batch"].is_null());
    let start = f.start();
    let accepted = f.post(start.clone(), 202);
    assert_eq!(accepted["batch"]["status"], "running");
    assert_eq!(accepted["batch"]["worker"], "auto");
    assert_eq!(accepted["can_start"], false);
    assert_ne!(before["batch_revision"], accepted["batch_revision"]);
    let batch = f.done();
    assert_eq!(batch["status"], "completed", "{batch}");
    assert_eq!(f.get()["batch"], batch);
    assert_eq!(f.get()["remaining_today"], 2);
    for task in batch["tasks"].as_array().unwrap() {
        assert_eq!(task["status"], "completed");
        assert_eq!(task["worker"], "example");
        assert!(task["request"].is_null());
        assert!(task["run_id"]
            .as_str()
            .is_some_and(crate::runs::valid_run_id));
    }
    assert_eq!(
        *f.host.calls.lock().unwrap(),
        [
            "run One",
            "status run-20261215-110000-0001",
            "status run-20261215-110000-0001",
            "run Two",
            "status run-20261215-110000-0004",
            "status run-20261215-110000-0004",
            "run Three",
            "status run-20261215-110000-0007"
        ]
    );
    assert_eq!(f.store.load_runs("demo").unwrap().runs.len(), 3);
    f.post(start, 409);
    f.post(f.start(), 409); // only two daily slots left
    let mut restarted = f.state.clone();
    restarted.batches = Batches::default();
    let mut previous = f.start();
    previous["tasks"] = json!(["Four", "Five"]);
    assert_eq!(f.get()["can_start"], true);
    let old = serde_json::from_value(previous).unwrap();
    let reply = handle(restarted.clone(), "demo".into(), Some(old));
    assert_eq!(reply.status(), StatusCode::CONFLICT);
    assert!(restarted.batches.lock().lists.is_empty());
    assert_eq!(f.host.calls.lock().unwrap().len(), 8);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_follow_up_on_the_prior_run_blocks_the_next_task() {
    let f = Fixture::new("follow_up").await;
    f.post(f.start(), 202);
    let done = f.done();
    assert_eq!(done["status"], "blocked");
    assert_eq!(done["tasks"][0]["status"], "completed");
    assert_eq!(done["tasks"][1]["status"], "blocked");
    assert!(done["tasks"][1]["started_at"].is_null());
    assert_eq!(f.host.calls.lock().unwrap().len(), 3);
    assert_eq!(f.store.load_runs("demo").unwrap().runs.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_survives_reload_and_excludes_racing_single_and_alias_launches() {
    let f = Fixture::new("running").await;
    let start = f.start();
    let accepted = f.post(start.clone(), 202);
    f.wait();
    let status = f.get();
    let id = &accepted["batch"]["id"];
    assert_eq!(status["batch"]["id"], *id);
    assert_eq!(status["batch"]["tasks"][0]["status"], "running");
    assert!(status["batch"]["tasks"][0]["worker"].is_null());
    assert!(status["batch"]["tasks"][0]["run_id"].is_null());
    f.post(start, 409);
    f.post(json!({"action":"stop","id":"wrong"}), 409);
    let denied = ureq::delete(&format!("{}/api/local/factories/demo", f.base))
        .set("cf-access-authenticated-user-email", OWNER)
        .call();
    assert!(matches!(denied, Err(ureq::Error::Status(409, _))));
    let list = f.request("/api/local/factories", None, OWNER, 200);
    let local = &list["factories"][0];
    assert_eq!(local["batch_supported"], true);
    assert_eq!(local["batch"]["current"], 1);
    assert_eq!(local["batch"]["id"], *id);
    assert_eq!(local["batch"]["total"], 3);
    f.request(
        "/api/local/factories/demo/run",
        Some(json!({"task":"manual"})),
        OWNER,
        409,
    );
    let (mut recipe, state) = f.store.load("demo").unwrap();
    recipe.name = "alias".into();
    f.store.save_eva_only(&recipe, &state).unwrap();
    let alias = f.request("/api/local/factories/alias/batch", None, OWNER, 200);
    assert_eq!(alias["can_start"], false);
    f.request(
        "/api/local/factories/alias/run",
        Some(json!({"task":"manual"})),
        OWNER,
        409,
    );
    let stop = json!({"action":"stop","id":id});
    f.request(PATH, Some(stop.clone()), "guest@example.test", 403);
    assert_eq!(f.post(stop.clone(), 200)["batch"]["status"], "stopping");
    f.resume.send(()).unwrap();
    let done = f.done();
    assert_eq!(done["status"], "stopped");
    assert_eq!(done["tasks"][0]["status"], "completed");
    assert_eq!(done["tasks"][1]["status"], "skipped");
    assert_eq!(f.post(stop, 200)["batch"], done);
    assert_eq!(f.host.calls.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_preflight_leaves_the_ledger_empty() {
    let f = Fixture::new("probe").await;
    let start = f.post(f.start(), 202);
    f.wait();
    let done = f.post(json!({"action":"stop","id":start["batch"]["id"]}), 200);
    f.resume.send(()).unwrap();
    assert_eq!(done["batch"]["status"], "stopped");
    assert!(f.host.calls.lock().unwrap().is_empty());
    assert!(!f.store.runs_path("demo").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_review_or_lower_access_never_starts_a_worker() {
    let f = Fixture::new("ok").await;
    let start = f.start();
    f.request(PATH, None, "guest@example.test", 403);
    f.request(PATH, Some(start.clone()), "guest@example.test", 403);
    f.request(
        &format!("{PATH}?machine=other"),
        Some(start.clone()),
        OWNER,
        400,
    );
    for invalid in [
        json!({"confirm":false}),
        json!({"extra":true}),
        json!({"tasks":["One"]}),
        json!({"tasks":["One"," One "]}),
        json!({"tasks":["One",""]}),
        json!({"tasks":["One","--help"]}),
        json!({"tasks":["One","x".repeat(4001)]}),
        json!({"tasks":["One","private :L$$ text"]}),
        json!({"tasks":["One","Two","Three","4","5","6","7","8","9","10","11"]}),
    ] {
        let mut req = start.clone();
        req.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        f.post(req, 400);
    }
    let mut stale = start.clone();
    stale["expected_recipe_revision"] = json!("old");
    f.post(stale, 409);
    eva_worklevel::set(
        f.home.path(),
        WorkLevel::Safe,
        eva_worklevel::SetFrom::Computer,
    )
    .unwrap();
    assert_eq!(f.get()["can_start"], false);
    f.post(start, 409);
    f.post(f.start(), 409);
    eva_worklevel::set(
        f.home.path(),
        WorkLevel::Turbo,
        eva_worklevel::SetFrom::Computer,
    )
    .unwrap();
    let (mut recipe, state) = f.store.load("demo").unwrap();
    recipe.level = FactoryLevel::Assisted;
    f.store.save_eva_only(&recipe, &state).unwrap();
    assert_eq!(f.get()["can_start"], false);
    f.post(f.start(), 409);
    assert!(f.host.calls.lock().unwrap().is_empty());
    assert!(!f.store.runs_path("demo").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permission_evidence_and_history_changes_block_the_next_dispatch() {
    for case in [
        "level", "restore", "trust", "checks", "absent", "empty", "recipe", "linked", "ledger",
    ] {
        let f = Fixture::new("running").await;
        f.post(f.start(), 202);
        f.wait();
        let (mut recipe, mut state) = f.store.load("demo").unwrap();
        match case {
            "level" | "restore" => {
                eva_worklevel::set(
                    f.home.path(),
                    WorkLevel::Safe,
                    eva_worklevel::SetFrom::Computer,
                )
                .unwrap();
                assert_eq!(f.get()["work_level"], "safe");
                if case == "restore" {
                    eva_worklevel::set(
                        f.home.path(),
                        WorkLevel::Turbo,
                        eva_worklevel::SetFrom::Computer,
                    )
                    .unwrap();
                    assert_eq!(f.get()["work_level"], "turbo");
                }
            }
            "trust" => fs::remove_file(f.store.trust_path()).unwrap(),
            "absent" => fs::remove_file(f.store.state_path("demo")).unwrap(),
            "empty" => fs::write(f.store.state_path("demo"), "").unwrap(),
            "linked" => fs::write(
                FactoryStore::folder_recipe_path(Path::new(&recipe.folder)),
                "",
            )
            .unwrap(),
            "ledger" => fs::write(f.store.runs_path("demo"), "[malformed").unwrap(),
            "recipe" => {
                recipe.worker = "other".into();
                f.store.save_eva_only(&recipe, &state).unwrap();
            }
            "checks" => {
                state.checks_proven = false;
                f.store.save_eva_only(&recipe, &state).unwrap();
            }
            _ => unreachable!(),
        }
        f.resume.send(()).unwrap();
        let done = f.done();
        assert!(
            matches!(done["status"].as_str(), Some("failed" | "blocked")),
            "{case} {done}"
        );
        if case == "ledger" {
            assert_eq!(done["tasks"][1]["status"], "skipped");
        } else {
            assert_eq!(done["tasks"][0]["status"], "completed", "{case}");
            assert_eq!(done["tasks"][1]["status"], "blocked", "{case}");
            assert!(done["tasks"][1]["started_at"].is_null());
        }
        assert_eq!(done["tasks"][2]["status"], "skipped");
        assert_eq!(
            f.host
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with("run "))
                .count(),
            1
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_zero_exit_is_never_sufficient_to_advance() {
    for case in [
        "question",
        "approval",
        "failed",
        "unknown",
        "guard",
        "held",
        "stage",
        "not_run",
        "wrong_folder",
        "wrong_task",
        "wrong_check",
        "wrong_id",
        "old",
        "unproven",
        "wrong_proof",
        "missing_artifacts",
        "missing_proof",
        "error",
        "omp_failure",
        "missing",
        "invalid",
        "exit",
        "panic",
    ] {
        let f = Fixture::new(case).await;
        f.post(f.start(), 202);
        let done = f.done();
        assert!(
            matches!(done["status"].as_str(), Some("failed" | "blocked")),
            "{case} {done}"
        );
        assert_eq!(done["tasks"][1]["status"], "skipped", "{case}");
        let expected = usize::from(case != "missing");
        assert_eq!(
            f.host
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.starts_with("run "))
                .count(),
            expected,
            "{case}"
        );
        if matches!(case, "approval" | "question") {
            assert!(done["tasks"][0]["run_id"].is_string());
            assert_eq!(done["tasks"][0]["worker"], "example");
            assert_eq!(
                done["tasks"][0]["request"],
                if case == "approval" {
                    "approval"
                } else {
                    "input"
                }
            );
            assert!(done["tasks"][0]["message"]
                .as_str()
                .unwrap()
                .contains("decision"));
        }
        if matches!(case, "wrong_id" | "wrong_task" | "old" | "invalid") {
            assert!(done["tasks"][0]["worker"].is_null());
            assert!(done["tasks"][0]["request"].is_null());
            assert!(done["tasks"][0]["run_id"].is_null());
            assert!(done["message"].as_str().unwrap().contains("Check Runs"));
        }
        if matches!(case, "omp_failure" | "error" | "exit") {
            let first = &done["tasks"][0];
            assert_eq!(first["status"], "failed");
            assert!(first["run_id"].is_null() && first["worker"].is_null());
            let message = first["message"].as_str().unwrap();
            assert!(message.contains("Check Runs"));
            assert_eq!(message.contains("OMP preset"), case == "omp_failure");
            assert_eq!(f.host.calls.lock().unwrap().len(), 1);
            assert!(!done.to_string().contains("private"));
            assert!(!done.to_string().contains("hidden machine failure"));
        }
        if case == "failed" {
            let first = &done["tasks"][0];
            assert_eq!(first["run_id"], "run-20261215-110000-0001");
            assert_eq!(first["worker"], "example");
            assert!(first["message"].as_str().unwrap().contains("linked run"));
        }
    }
}
