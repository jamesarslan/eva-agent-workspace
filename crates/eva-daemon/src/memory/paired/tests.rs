use super::*;
use eva_machines::{Machines, SystemHost};
use serde_json::Value;

const TARGET: &str = "user@192.0.2.10";
const LABEL: &str = "demo-box";

#[derive(Clone)]
struct Host {
    db: EvaDb,
    home: projects::Home,
    pending: Approvals,
}

impl Transport for Host {
    async fn exchange(&self, argv: &[String], body: &[u8]) -> Option<Vec<u8>> {
        assert_eq!(&argv[argv.len() - 3..], ["--", TARGET, COMMAND]);
        for option in [
            "BatchMode=yes",
            "StrictHostKeyChecking=yes",
            "ClearAllForwardings=yes",
            "-T",
            "-a",
            "-x",
        ] {
            assert!(argv.iter().any(|a| a == option));
        }
        let request: Wire = serde_json::from_slice(body).unwrap();
        assert!(!argv.join(" ").contains(&request.folder));
        let result = match host(&self.db, &self.home, &self.pending, request) {
            Ok(report) => json!(report),
            Err(status) => json!({"status":status.as_u16()}),
        };
        assert!(!result.to_string().contains("remote-only"));
        serde_json::to_vec(&result).ok()
    }
}

struct Trial {
    _scratch: tempfile::TempDir,
    local: MemoryApiState,
    remote: Host,
    folder: String,
    thread: String,
    checks: Checks,
}

impl Trial {
    fn new() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let base = scratch.path().canonicalize().unwrap();
        let folder = base.join("project $(sample)");
        fs::create_dir(&folder).unwrap();
        let local = MemoryApiState {
            db: EvaDb::open_daemon(&base.join("local")).unwrap().0,
            cfg: Arc::new(EvaConfig::default()),
        };
        Machines::new(local.db.data_dir(), SystemHost::new())
            .save(LABEL, TARGET)
            .unwrap();
        let remote = Host {
            db: EvaDb::open_daemon(&base.join("remote")).unwrap().0,
            home: projects::Home::new(base),
            pending: Approvals::default(),
        };
        let projects::AddOutcome::Added(project) = projects::add_project(&remote.db, &folder, None).unwrap() else {
            panic!()
        };
        let thread = remote
            .db
            .create_thread_in_project("eva", "Demo", Some(&project.id))
            .unwrap()
            .id;
        Self {
            _scratch: scratch,
            local,
            remote,
            folder: folder.to_str().unwrap().into(),
            thread,
            checks: Checks::default(),
        }
    }

    fn check(&self) -> Value {
        json!({"machine":LABEL, "folder":self.folder})
    }

    async fn send(&self, request: Value, status: u16) -> Value {
        let response = proxy(
            State((self.local.clone(), self.checks.clone(), self.remote.clone())),
            HeaderMap::new(),
            Ok(Json(serde_json::from_value(request).unwrap())),
        )
        .await;
        assert_eq!(response.status().as_u16(), status);
        let body = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    async fn edit(&self) -> Value {
        let report = self.send(self.check(), 200).await;
        assert_eq!(report["target"], TARGET);
        assert_eq!(report["folder"], self.folder);
        assert_eq!(report["expires_in_seconds"], 120);
        json!({"machine":LABEL, "folder":self.folder,"confirmation_id":report["confirmation_id"],"enabled":true,"auto_practices":true})
    }
}

#[tokio::test]
async fn paired_memory_changes_only_the_existing_project_on_its_own_host() {
    let t = Trial::new();
    let db = &t.remote.db;
    let path = Path::new(&t.folder);
    let initial = t.send(t.check(), 200).await;
    assert_eq!(initial["exists"], false);
    assert_eq!(db.list_memory_scopes().unwrap().len(), 1);
    let request = t.edit().await;
    let result = t.send(request.clone(), 200).await;
    assert_eq!(
        result,
        json!({"machine":LABEL,"target":TARGET,"port":null,"folder":t.folder,"exists":true,"enabled":true,"auto_practices":true,"entry_count":0})
    );
    t.send(request, 409).await;
    assert!(db.remember_marked_line(Some(path), "Decision: remote-only").unwrap());
    assert!(db
        .memory_for_chat(&t.local.cfg, "local-owner", &t.thread, "Decision")
        .unwrap()
        .contains("remote-only"));
    assert!(db
        .render_scoped_for_request(Some(path), "Decision")
        .unwrap()
        .contains("remote-only"));
    assert!(t.local.db.render_scoped_for_request(Some(path), "Decision").is_none());
    assert_eq!(t.local.db.list_memory_scopes().unwrap().len(), 1);
    assert_eq!(t.send(t.check(), 200).await["entry_count"], 1);

    db.bind_memory_scope(Some(&t.folder), Some("remote-only"), true, true)
        .unwrap();
    let mut disable = t.edit().await;
    disable["enabled"] = json!(false);
    t.send(disable, 200).await;
    assert!(db
        .memory_for_chat(&t.local.cfg, "local-owner", &t.thread, "Decision")
        .is_none());
    assert!(!db.remember_marked_line(Some(path), "Decision: another").unwrap());
    let saved = db
        .list_memory_scopes()
        .unwrap()
        .into_iter()
        .find(|s| s.kind == "folder")
        .unwrap();
    assert_eq!(
        (
            saved.label.as_str(),
            saved.entry_count,
            saved.enabled,
            saved.auto_practices
        ),
        ("remote-only", 1, false, true)
    );
}

#[tokio::test]
async fn paired_memory_rejects_stale_machine_owner_folder_and_confirmation() {
    let mut t = Trial::new();
    let machines = Machines::new(t.local.db.data_dir(), SystemHost::new());
    let mut edit = t.edit().await;
    edit["folder"] = json!(format!("{}/other", t.folder));
    t.send(edit, 409).await;
    let expired = t.edit().await;
    t.checks
        .lock()
        .unwrap()
        .get_mut(expired["confirmation_id"].as_str().unwrap())
        .unwrap()
        .0 = Instant::now();
    t.send(expired, 409).await;
    let restarted = t.edit().await;
    t.remote.pending = Approvals::default();
    t.send(restarted, 409).await;
    let owner = t.edit().await;
    let mut second = t.local.clone();
    Arc::make_mut(&mut second.cfg)
        .server
        .cf_access_allowed_emails
        .push("other@example.com".into());
    let mut headers = HeaderMap::new();
    headers.insert(
        "cf-access-authenticated-user-email",
        "other@example.com".parse().unwrap(),
    );
    let denied = proxy(
        State((second, t.checks.clone(), t.remote.clone())),
        headers,
        Ok(Json(serde_json::from_value(owner).unwrap())),
    )
    .await;
    assert_eq!(denied.status(), StatusCode::CONFLICT);
    let changed = t.edit().await;
    machines.save_with_port(LABEL, TARGET, Some(2222)).unwrap();
    t.send(changed, 409).await;
    let rebound = t.edit().await;
    machines.save("other", TARGET).unwrap();
    machines.save(LABEL, "user@192.0.2.11").unwrap();
    t.send(rebound, 409).await;
    machines.save("Demo-Box", TARGET).unwrap();
    t.send(t.check(), 400).await;
    Arc::make_mut(&mut t.local.cfg)
        .server
        .cf_access_allowed_emails
        .push("owner@example.com".into());
    t.send(t.check(), 403).await;
    assert_eq!(t.remote.db.list_memory_scopes().unwrap().len(), 1);
}

#[tokio::test]
async fn paired_memory_rechecks_scope_and_project_before_every_write() {
    let t = Trial::new();
    let db = &t.remote.db;
    let first = t.edit().await;
    let second = t.edit().await;
    t.send(first, 200).await;
    t.send(second, 409).await;
    let changed = t.edit().await;
    db.bind_memory_scope(Some(&t.folder), None, false, false).unwrap();
    t.send(changed, 409).await;
    assert_eq!(t.send(t.check(), 200).await["enabled"], false);
    let project = Path::new(&t.folder);
    let sibling = project.with_file_name("sibling");
    fs::create_dir(&sibling).unwrap();
    for folder in [&sibling, &project.join("missing")] {
        t.send(json!({"machine":LABEL,"folder":folder}), 404).await;
    }
    let prior = t.edit().await;
    fs::rename(project, project.with_file_name("old")).unwrap();
    std::os::unix::fs::symlink(&sibling, project).unwrap();
    t.send(prior, 404).await;
    fs::remove_file(project).unwrap();
    fs::create_dir(project).unwrap();
    let stale = t.edit().await;
    fs::rename(project, project.with_file_name("replacement")).unwrap();
    fs::create_dir(project).unwrap();
    t.send(stale, 409).await;
    let gone = t.edit().await;
    db.open_conn()
        .unwrap()
        .execute("UPDATE projects SET shown=0", [])
        .unwrap();
    t.send(gone, 404).await;
    assert!(db.render_scoped_for_request(Some(project), "Decision").is_none());
}

#[tokio::test]
async fn paired_memory_rejects_malformed_requests_and_missing_helpers() {
    let t = Trial::new();
    for invalid in [
        json!({"enabled":true}),
        json!({"confirmation_id":"unknown"}),
        json!({"body":"text"}),
        json!({"auto_practices":true}),
    ] {
        let mut request = t.check();
        request
            .as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        assert!(serde_json::from_value::<Request>(request).is_err());
    }
    for bad in [
        "",
        "/",
        "~",
        "/../project",
        "/home//project",
        "/home/./project",
        "/home/project\n",
    ] {
        t.send(json!({"machine":LABEL,"folder":bad}), 400).await;
    }
    #[derive(Clone)]
    struct Unsupported;
    impl Transport for Unsupported {
        async fn exchange(&self, _: &[String], _: &[u8]) -> Option<Vec<u8>> {
            Some(br#"{"message":"untrusted response"}"#.to_vec())
        }
    }
    let response = proxy(
        State((t.local.clone(), t.checks.clone(), Unsupported)),
        HeaderMap::new(),
        Ok(Json(serde_json::from_value(t.check()).unwrap())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert!(
        !String::from_utf8_lossy(&axum::body::to_bytes(response.into_body(), 4096).await.unwrap())
            .contains("untrusted")
    );
    assert!(t.checks.lock().unwrap().is_empty());
}
