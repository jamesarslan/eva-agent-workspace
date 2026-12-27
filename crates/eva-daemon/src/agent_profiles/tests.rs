use super::*;

#[cfg(unix)]
mod host_browser;
#[cfg(unix)]
mod pi_device;

struct Scratch {
    path: PathBuf,
    accounts: Arc<Accounts>,
}
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("eva profile {}", Uuid::new_v4().simple()));
        std::fs::create_dir(&path).unwrap();
        let db = EvaDb::open(path.join("eva.db")).unwrap();
        Self {
            path,
            accounts: Arc::new(Accounts::new(Arc::new(EvaConfig::default()), db)),
        }
    }
    fn add(&self, agent: &str, label: &str) -> Row {
        add(&self.accounts.db, agent.into(), label.into(), None).unwrap()
    }
    #[cfg(unix)]
    fn script(&self, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let file = self.path.join(name);
        std::fs::write(&file, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        file
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn windows_profile_respects_explicit_omp_executable_over_path() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name| {
        let path = dir.path().join(name);
        std::fs::write(&path, "fixture only").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        path
    };
    let fallback = file("omp.exe");
    let pinned = file("selected.EXE");
    let env = |path: &std::path::Path| BinEnv {
        path: Some(dir.path().as_os_str().to_owned()),
        overrides: [("WB_OMP_BIN".into(), path.to_str().unwrap().into())].into(),
        ..Default::default()
    };
    assert_eq!(env(&pinned).resolve("omp.exe"), Some(fallback));
    assert_eq!(windows_profile_binary(&env(&pinned), "omp"), Some(pinned));
    for path in [file("omp.cmd"), dir.path().join("missing.exe"), "relative.exe".into()] {
        assert!(windows_profile_binary(&env(&path), "omp").is_none());
    }
}

#[test]
fn codex_model_is_scoped_to_exec_for_start_and_resume() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    let row = f.add("codex", "Design");
    let selected = Selected {
        db: db.clone(), bin: PathBuf::from("codex"), provider: "chatgpt".into(), pi: None,
        _lease: Lease::claim(db, &row.id, false).unwrap(), row,
    };
    let mut args = vec!["exec".into(), "--json".into(), "-".into()];
    selected.apply_model(None, &mut args).unwrap();
    assert_eq!(args.len(), 3);
    conn(db).unwrap().execute("INSERT INTO agent_choices(id,model) VALUES(?1,'sample-model')", [selected.id()]).unwrap();
    selected.apply_model(None, &mut args).unwrap();
    assert_eq!(args, ["exec", "--model", "sample-model", "--json", "-"]);
    let mut resume = vec!["exec".into(), "resume".into(), "sample".into(), "-".into()];
    selected.apply_model(None, &mut resume).unwrap();
    assert_eq!(resume, ["exec", "--model", "sample-model", "resume", "sample", "-"]);
}

#[tokio::test]
async fn preferred_agent_switches_and_removal_clears_the_choice() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    let c = conn(db).unwrap();
    let mut ids = Vec::new();
    for label in ["Design", "Support"] {
        let row = f.add("codex", label);
        record(db, &row, status::subject("chatgpt", Some(label), None)).unwrap();
        change(f.accounts.clone(), "owner".into(), Request::Prefer {
            id: row.id.clone(), enabled: true
        }).await.unwrap();
        ids.push(row.id);
    }
    assert!(!choice(&c, &ids[0]).unwrap().1);
    assert!(choice(&c, &ids[1]).unwrap().1);
    assert!(change(f.accounts.clone(), "owner".into(), Request::SetModel {
        id: ids[1].clone(), model: "--bad".into()
    }).await.is_err());
    change(f.accounts.clone(), "owner".into(), Request::Remove { id: ids[1].clone() }).await.unwrap();
    assert_eq!(choice(&c, &ids[1]).unwrap(), (String::new(), false));
}

#[test]
fn profile_checks_pin_an_identity_without_displaying_or_storing_it() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    let row = f.add("codex", "Design");
    let other = f.add("codex", "Support");
    assert!(matches!(
        add(db, "omp".into(), "design".into(), None),
        Err(NAME_TAKEN)
    ));
    assert!(add(db, "codex".into(), "Other".into(), Some("team".into())).is_err());
    assert!(add(db, "omp".into(), "Other".into(), Some("../team".into())).is_err());
    let native = add(db, "omp".into(), "Team".into(), Some("daily".into())).unwrap();
    assert_eq!(native.profile.as_deref(), Some("daily"));
    assert!(matches!(
        add(db, "omp".into(), "Same".into(), Some("daily".into())),
        Err(ALREADY_LINKED)
    ));
    let identity = |value: &str| status::subject("chatgpt", Some(value), None);
    let (a, _) = record(db, &row, identity("hidden-subject")).unwrap();
    let (b, _) = record(db, &other, identity("hidden-subject")).unwrap();
    assert_ne!(a.fingerprint, b.fingerprint);
    assert!(matches!(
        record(db, &a, identity("changed-subject")),
        Err(CHANGED)
    ));
    let reopened = EvaDb::open(f.path.join("eva.db")).unwrap();
    let changed = lookup(&reopened, &a.id).unwrap();
    assert_eq!(changed.state, "changed");
    assert_eq!(changed.fingerprint, a.fingerprint);
    let result = list(&f.accounts.cfg, &reopened, &conn(&reopened).unwrap()).unwrap();
    let text = serde_json::to_string(&result).unwrap();
    for token in [
        "hidden-subject",
        "changed-subject",
        "fingerprint",
        "agent-profiles/",
    ] {
        assert!(!text.contains(token));
    }
    for file in std::fs::read_dir(&f.path)
        .unwrap()
        .flatten()
        .filter(|e| e.path().is_file())
    {
        let bytes = std::fs::read(file.path()).unwrap();
        assert!(!bytes.windows(14).any(|s| s == b"hidden-subject"));
    }
}

#[tokio::test]
async fn sign_in_actions_return_the_same_model_and_default_as_the_profile_list() {
    let f = Scratch::new();
    let a = &f.accounts;
    let row = f.add("codex", "Studio");
    record(&a.db, &row, status::subject("chatgpt", Some("example"), None)).unwrap();
    let id = row.id;
    conn(&a.db).unwrap().execute(
        "INSERT INTO agent_choices(id,model) VALUES(?1,'sample-model')", [&id],
    ).unwrap();
    for (action, model, preferred) in [
        (Request::Prefer { id: id.clone(), enabled: true }, "sample-model", true),
        (Request::SetModel { id: id.clone(), model: String::new() }, "", true),
        (Request::Prefer { id: id.clone(), enabled: false }, "", false),
    ] {
        let response = change(a.clone(), "owner".into(), action).await.unwrap();
        let profile = &response["profile"];
        assert_eq!(profile["model"], model);
        assert_eq!(profile["preferred"], preferred);
        assert_eq!(profile, &list_all(&a.cfg, &a.db).unwrap()[0]);
    }
}

#[tokio::test]
async fn named_accounts_exclude_relink_and_removal_until_the_last_run_stops() {
    let f = Scratch::new();
    let a = &f.accounts;
    let row = f.add("omp", "First");
    let second = f.add("omp", "Second");
    let key = |id: &str| Lease::claim(&a.db, id, false).unwrap();
    let one = key(&row.id);
    let two = key(&row.id);
    let other = Lease::claim(&a.db, &second.id, true).unwrap();
    assert!(matches!(Lease::claim(&a.db, &second.id, false), Err(BUSY)));
    drop(other);
    drop(one);
    for action in [
        Request::SignIn {
            id: row.id.clone(),
            method: "browser".into(),
        },
        Request::Remove { id: row.id.clone() },
        Request::Check { id: row.id.clone() },
    ] {
        assert_eq!(
            change(a.clone(), "owner".into(), action).await.unwrap_err(),
            BUSY
        );
    }
    drop(two);
    assert!(
        change(
            a.clone(),
            "owner".into(),
            Request::Remove { id: row.id.clone() }
        )
        .await
        .unwrap()["removed"]
            == true
    );
    assert!(lookup(&a.db, &row.id).is_err());
    assert!(native::profile_dir(&a.db.data_dir(), &row.id, false)
        .unwrap()
        .is_dir());
    assert!(lookup(&a.db, &second.id).is_ok());
    assert!(matches!(
        acquire(&a.cfg, &a.db, &second.id, "claude", None).await,
        Err(MISSING)
    ));
}

#[tokio::test]
async fn profile_actions_require_the_owner_and_reject_extra_fields() {
    let f = Scratch::new();
    let mut cfg = EvaConfig::default();
    cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let a = Arc::new(Accounts::new(Arc::new(cfg), f.accounts.db.clone()));
    let mut h = HeaderMap::new();
    let data = Bytes::from_static(br#"{"action":"add","label":"A","agent":"codex"}"#);
    let send = |h, b| act(State(a.clone()), h, b);
    let denied = send(h.clone(), data.clone()).await;
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    assert_eq!(denied.headers()["cache-control"], "no-store");
    h.insert(
        "cf-access-authenticated-user-email",
        "owner@example.com".parse().unwrap(),
    );
    assert_eq!(
        send(h.clone(), data.clone()).await.status(),
        StatusCode::BAD_REQUEST
    );
    h.insert("content-type", "application/json".parse().unwrap());
    assert_eq!(
        send(
            h.clone(),
            Bytes::from_static(br#"{"action":"add","label":"A","agent":"codex","extra":0}"#)
        )
        .await
        .status(),
        StatusCode::BAD_REQUEST
    );
    let ok = send(h, data).await;
    assert_eq!(ok.status(), StatusCode::OK);
    assert_eq!(ok.headers()["cache-control"], "no-store");
    let rows = a.describe().await.unwrap();
    assert_eq!(rows["vendor_profiles"].as_array().unwrap().len(), 1);
    assert_eq!(rows["model_connections"], json!([]));
    assert_eq!(rows["vendor_profiles"][0]["ready"], false);
}

#[test]
fn named_chat_reports_safety_separately_from_sign_in() {
    let f = Scratch::new();
    let a = &f.accounts;
    for (name, allowed) in [
        ("codex", true),
        ("claude", true),
        ("omp", true),
        ("freehand", false),
    ] {
        let row = f.add(name, name);
        let value = row.public(&a.cfg, &a.db).unwrap();
        assert_eq!(value["chat_allowed"], allowed, "{name}");
        assert_eq!(value["ready"], false);
    }
    assert!(!chat_allowed(&a.db, "unknown"));
}

#[tokio::test]
async fn adding_another_sign_in_distinguishes_a_taken_name_from_an_existing_link() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    register(db, "codex".into(), "Öppet".into(), None, true).unwrap();
    register(db, "omp".into(), "Desk".into(), None, true).unwrap();
    register(db, "omp".into(), "Studio".into(), Some("studio".into()), true).unwrap();
    let mut headers = HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());
    for (agent, label, profile, existing, code) in [
        ("omp", "öPPET", None, false, "agent_profile_name_taken"),
        ("claude", "Desk", None, false, "agent_profile_name_taken"),
        ("codex", "Spare", None, true, "agent_profile_already_linked"),
        ("omp", "Spare", None, true, "agent_profile_already_linked"),
        ("omp", "Desk", Some("studio"), true, "agent_profile_already_linked"),
    ] {
        let body = json!({"action":"add", "agent":agent, "label":label,
            "profile":profile, "existing":existing});
        let response = act(
            State(f.accounts.clone()),
            headers.clone(),
            Bytes::from(body.to_string()),
        ).await;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(response.headers()["cache-control"], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), 1024).await.unwrap();
        let reply: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(reply["code"], code);
        assert!(!reply.to_string().contains(label));
    }
    assert_eq!(list_all(&f.accounts.cfg, db).unwrap().len(), 3);
    for agent in ["codex", "omp", "claude"] {
        let row = f.add(agent, &format!("Spare {agent}"));
        assert!(!row.existing);
        assert_eq!(row.state, "saved");
    }
}

#[test]
fn native_profiles_do_not_override_project_safety_or_presets() {
    let allowed = |a, p, d, s, t, l| compatible(a, p, d, s, t, l).is_ok();
    for a in ["codex", "omp", "claude"] {
        assert!(allowed(
            a,
            "default",
            false,
            false,
            TrustMode::Ask,
            WorkLevel::Turbo
        ));
        assert!(!allowed(
            a,
            "custom",
            false,
            false,
            TrustMode::Ask,
            WorkLevel::Turbo
        ));
        assert!(!allowed(
            a,
            "",
            true,
            false,
            TrustMode::Ask,
            WorkLevel::Turbo
        ));
        assert!(!allowed(
            a,
            "",
            false,
            true,
            TrustMode::Ask,
            WorkLevel::Turbo
        ));
        assert!(!allowed(
            a,
            "",
            false,
            false,
            TrustMode::ExperiencedEngineer,
            WorkLevel::Safe
        ));
    }
    assert!(!allowed(
        "freehand",
        "",
        false,
        false,
        TrustMode::Ask,
        WorkLevel::Turbo
    ));
    assert!(!allowed(
        "agy",
        "",
        false,
        false,
        TrustMode::Strict,
        WorkLevel::Turbo
    ));
}

#[tokio::test]
async fn existing_sign_ins_cannot_be_overwritten_by_the_add_account_dialog() {
    let f = Scratch::new();
    let a = &f.accounts;
    let row = register(&a.db, "codex".into(), "This computer".into(), None, true).unwrap();
    assert!(matches!(
        register(&a.db, "codex".into(), "Another label".into(), None, true),
        Err(ALREADY_LINKED)
    ));
    assert!(matches!(
        codex::begin(a.clone(), "owner", &row.id, "browser").await,
        Err(INVALID)
    ));
    assert!(change(
        a.clone(),
        "owner".into(),
        Request::SignIn {
            id: row.id.clone(),
            method: "device".into()
        }
    )
    .await
    .is_err());
    let omp = register(&a.db, "omp".into(), "Current".into(), None, true).unwrap();
    assert_eq!(omp.profile.as_deref(), Some("default"));
    let other = f.add("codex", "New login");
    assert!(!other.existing);
    assert_ne!(other.id, row.id);
    assert_eq!(lookup(&a.db, &row.id).unwrap().state, "saved");
}

#[cfg(unix)]
fn fake_server(f: &Scratch, method: &str) -> PathBuf {
    let device = method == "device";
    let challenge = if device {
        json!({"type":"chatgptDeviceCode","verificationUrl":"https://auth.openai.com/codex/device","userCode":"TEST-1234","loginId":"login"})
    } else {
        json!({"type":"chatgpt","authUrl":"https://auth.openai.com/oauth/authorize?state=mock","loginId":"login"})
    };
    let messages = if method == "cancel" {
        r#"IFS= read -r line
case "$line" in *account/login/cancel*) echo cancelled > "$CODEX_HOME/finished"; echo '{"id":4,"result":{"status":"canceled"}}';; *) exit 5;; esac"#
    } else {
        r#"echo '{"method":"account/login/completed","params":{"loginId":"other","success":false}}'
echo '{"method":"account/login/completed","params":{"loginId":"login","success":true}}'
IFS= read -r line
case "$line" in *account/read*) echo '{"id":2,"result":{"account":{"type":"chatgpt","email":"example","planType":"plus"},"requiresOpenaiAuth":true}}';; *) exit 6;; esac"#
    };
    let body=r#"test "$*" = "app-server --listen stdio://"
test -d "$CODEX_HOME"
IFS= read -r line
case "$line" in *initialize*) echo '{"id":1,"result":{"userAgent":"sample"}}';; *) exit 2;; esac
IFS= read -r line
case "$line" in *initialized*) true;; *) exit 3;; esac
IFS= read -r line
case "$line" in *account/login/start*__KIND__*) echo '{"id":3,"result":__REPLY__}';; *) exit 4;; esac
__MESSAGES__"#
        .replace("__KIND__",if device{"chatgptDeviceCode"}else{"chatgpt"})
        .replace("__REPLY__",&challenge.to_string()).replace("__MESSAGES__",messages);
    f.script(method, &body)
}

#[cfg(unix)]
#[tokio::test]
async fn codex_browser_and_device_sign_in_are_owner_bound_and_never_appear_in_lists() {
    let f = Scratch::new();
    let a = &f.accounts;
    for method in ["device", "browser"] {
        let row = f.add("codex", method);
        let bin = fake_server(&f, method);
        let started = codex::begin_using(a.clone(), "owner", &row.id, method, Some(bin))
            .await
            .unwrap();
        assert_eq!(started["method"], method);
        assert_eq!(started.get("user_code").is_some(), method == "device");
        assert!(started.get("loginId").is_none());
        let id = started["request_id"].as_str().unwrap();
        assert!(matches!(
            codex::progress(a, "other", id, true),
            Err(EXPIRED)
        ));
        let final_state = tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let next = codex::progress(a, "owner", id, false).unwrap();
                if next["state"] != "pending" {
                    break next;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(final_state["state"], "complete");
        assert_eq!(lookup(&a.db, &row.id).unwrap().state, "ready");
        assert!(matches!(
            codex::progress(a, "owner", id, false),
            Err(EXPIRED)
        ));
        assert!(!in_use(&a.db, &row.id));
        let report = a.describe().await.unwrap().to_string();
        for field in [id, "TEST-1234", "auth.openai.com", "state=mock", "example"] {
            assert!(!report.contains(field));
        }
    }
}
#[cfg(unix)]
#[tokio::test]
async fn cancelling_codex_stops_the_matching_flow_and_requires_a_new_check() {
    let f = Scratch::new();
    let a = &f.accounts;
    let row = f.add("codex", "One");
    let bin = fake_server(&f, "cancel");
    let started = codex::begin_using(a.clone(), "owner", &row.id, "browser", Some(bin))
        .await
        .unwrap();
    let id = started["request_id"].as_str().unwrap();
    assert_eq!(
        codex::progress(a, "owner", id, false).unwrap()["state"],
        "pending"
    );
    assert!(matches!(Lease::claim(&a.db, &row.id, false), Err(BUSY)));
    assert_eq!(
        codex::progress(a, "owner", id, true).unwrap()["state"],
        "cancelled"
    );
    tokio::time::timeout(Duration::from_secs(60), async {
        while in_use(&a.db, &row.id) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    let marker = native::profile_dir(&a.db.data_dir(), &row.id, false)
        .unwrap()
        .join("finished");
    assert_eq!(std::fs::read_to_string(marker).unwrap(), "cancelled\n");
    assert_eq!(lookup(&a.db, &row.id).unwrap().state, "sign_in");
}

#[cfg(unix)]
#[tokio::test]
async fn omp_separates_verified_chatgpt_from_missing_and_ambiguous_sign_ins() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    let first = register(db, "omp".into(), "Everyday".into(), None, true).unwrap();
    let work = add(db, "omp".into(), "Studio".into(), Some("studio".into())).unwrap();
    let bin = f.script("omp", r#"
test "$*" = "--profile $OMP_PROFILE usage accounts --json --no-extensions"
case "$OMP_PROFILE" in
    default) echo '{"accounts":[{"provider":"openai-codex","identityKey":"example-subject"}]}' ;;
    studio) echo '{"accounts":[]}' ;;
    *) exit 1 ;;
esac"#);
    let (checked, _) = record(db, &first, status::probe(db, &first, &bin).await).unwrap();
    assert!(checked.omp_chatgpt && checked.state == "ready");
    assert!(matches!(record(db, &work, status::probe(db, &work, &bin).await), Err(NO_OMP_OAUTH)));
    let reopened = EvaDb::open(f.path.join("eva.db")).unwrap();
    let verified = lookup(&reopened, &first.id).unwrap();
    let empty = lookup(&reopened, &work.id).unwrap();
    assert!(verified.omp_chatgpt && !empty.omp_chatgpt);
    assert_eq!(empty.state, "omp_no_oauth");
    let report = verified.public(&f.accounts.cfg, &reopened).unwrap();
    assert!(!report.to_string().contains("example-subject"));
    if report["installed"] == true {
        assert_eq!(report["billing"], "ChatGPT via OMP");
    }
    let ambiguous = f.script("mixed", r#"echo '{"accounts":[{},{}]}'"#);
    let check = status::probe(&reopened, &verified, &ambiguous).await;
    assert!(matches!(record(&reopened, &verified, check), Err(MANY)));
    let mixed = lookup(&reopened, &first.id).unwrap();
    assert!(!mixed.omp_chatgpt && mixed.state == "multiple");
    assert_eq!(mixed.fingerprint, checked.fingerprint);
    assert!(!can_prefer(&reopened, &conn(&reopened).unwrap(), &mixed).unwrap());
}

#[test]
fn upgraded_omp_rows_need_a_fresh_check_for_a_provider_label() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE agent_profiles(
        id TEXT PRIMARY KEY, label TEXT, agent TEXT, profile TEXT, fingerprint BLOB,
        state TEXT, checked_at TEXT, existing INTEGER);
        INSERT INTO agent_profiles VALUES('demo','Daily','omp','default',X'00','ready',NULL,1);").unwrap();
    init(&db).unwrap();
    init(&db).unwrap();
    let old = db.query_row(SELECT, [], Row::read).unwrap();
    assert_eq!(old.state, "ready");
    assert!(!old.omp_chatgpt);
}

#[cfg(unix)]
#[tokio::test]
async fn omp_check_is_bound_to_the_expected_account_before_start_and_every_turn() {
    let f = Scratch::new();
    let a = &f.accounts;
    let id = "vp_0123456789abcdef0123456789abcdef";
    seed_test(&a.db, id, "omp", "openai-codex", "sample");
    let bin = f.script(
        "omp",
        r#"test "$*" = "--profile $OMP_PROFILE usage accounts --json --no-extensions"
if test -f switched; then value=changed; else value=sample; fi
printf '{"accounts":[{"provider":"openai-codex","identityKey":"%s"}]}\n' "$value""#,
    );
    let account = acquire(&a.cfg, &a.db, id, "omp", Some(bin.clone()))
        .await
        .unwrap();
    assert!(in_use(&a.db, id));
    let mut launch = Command::new(account.bin());
    account.bind(&mut launch).unwrap();
    assert_eq!(
        launch.get_args().collect::<Vec<_>>(),
        [
            "--profile",
            "eva-0123456789abcdef0123456789abcdef",
            "--offline",
            "--provider",
            "openai-codex"
        ]
    );
    account.recheck().await.unwrap();
    std::fs::write(
        native::profile_dir(&a.db.data_dir(), id, false)
            .unwrap()
            .join("switched"),
        "",
    )
    .unwrap();
    assert_eq!(account.recheck().await.unwrap_err(), CHANGED);
    assert_eq!(lookup(&a.db, id).unwrap().state, "changed");
    drop(account);
    assert!(!in_use(&a.db, id));
    assert!(matches!(
        acquire(&a.cfg, &a.db, id, "omp", Some(bin)).await,
        Err(MISSING)
    ));
}

#[test]
fn status_reads_at_the_same_time_do_not_look_like_a_running_session() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    let row = f.add("codex", "One");
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| (0..200).for_each(|_| assert!(!in_use(db, &row.id))));
        }
    });
    // A status read does not stop new work either.
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| for _ in 0..200 {
                let _ = in_use(db, &row.id);
            });
        }
        s.spawn(|| (0..200).for_each(|_| assert!(Lease::claim(db, &row.id, true).is_ok())));
    });
}

#[tokio::test]
async fn foreground_sign_in_reserves_only_its_profile_across_the_daemon() {
    let f = Scratch::new();
    let a = &f.accounts;
    let row = f.add("codex", "One");
    let other = f.add("codex", "Two");
    let guard = native::profile_guard(&a.db.data_dir(), &row.id, true).unwrap();
    assert!(in_use(&a.db, &row.id));
    let report = row.public(&a.cfg, &a.db).unwrap();
    assert_eq!(report["state"], "busy");
    assert_eq!(report["ready"], false);
    assert_eq!(report["in_use"], true);
    assert!(!in_use(&a.db, &other.id));
    assert!(Lease::claim(&a.db, &other.id, false).is_ok());
    assert!(matches!(
        acquire(&a.cfg, &a.db, &row.id, "codex", None).await,
        Err(BUSY)
    ));
    for action in [
        Request::SignIn {
            id: row.id.clone(),
            method: "browser".into(),
        },
        Request::Check { id: row.id.clone() },
        Request::Remove { id: row.id.clone() },
    ] {
        assert_eq!(
            change(a.clone(), "owner".into(), action).await.unwrap_err(),
            BUSY
        );
    }
    assert_eq!(lookup(&a.db, &row.id).unwrap().state, row.state);
    drop(guard);
    assert!(!in_use(&a.db, &row.id));
    assert!(Lease::claim(&a.db, &row.id, true).is_ok());
    let _shared = Lease::claim(&a.db, &row.id, false).unwrap();
    let active = row.public(&a.cfg, &a.db).unwrap();
    assert_ne!(active["state"], "busy");
    assert_eq!(active["in_use"], true);
}

#[cfg(unix)]
#[tokio::test]
async fn sign_out_runs_vendor_logout_bound_to_profile_and_refreshes_status() {
    let f = Scratch::new();
    let db = &f.accounts.db;
    let cfg = &f.accounts.cfg;

    // Separate Codex profile.
    let studio = f.add("codex", "Studio");
    record(db, &studio, status::subject("chatgpt", Some("studio-user"), None)).unwrap();
    let studio_dir = native::profile_dir(&db.data_dir(), &studio.id, false).unwrap();
    let marker = studio_dir.join("signed_in");
    std::fs::write(&marker, "yes").unwrap();
    let codex_log = f.path.join("codex.log");
    let codex_bin = f.script(
        "codex",
        &format!(
            r#"echo "$*|${{CODEX_HOME-}}" >> '{}'
if [ "$*" = "logout" ]; then
    test "$CODEX_HOME" = '{}'
    rm -f "$CODEX_HOME/signed_in"
    exit 0
fi
if [ "$*" = "app-server --listen stdio://" ]; then
    IFS= read -r _; echo '{{"id":1,"result":{{"userAgent":"demo"}}}}'
    IFS= read -r _
    IFS= read -r _
    if [ -f "$CODEX_HOME/signed_in" ]; then
        echo '{{"id":2,"result":{{"account":{{"type":"chatgpt","email":"example"}}}}}}'
    else
        echo '{{"id":2,"result":{{"account":null}}}}'
    fi
    exit 0
fi
exit 1"#,
            codex_log.display(),
            studio_dir.display()
        ),
    );

    // Busy profile is refused with the existing BUSY words without running logout.
    let busy = Lease::claim(db, &studio.id, false).unwrap();
    assert_eq!(
        sign_out_using(cfg, db, Some(studio.id.clone()), None, Some(codex_bin.clone())).await.unwrap_err(),
        BUSY
    );
    assert!(marker.exists());
    drop(busy);

    // Linked profile refuses and points to the computer's own sign-in.
    let linked = register(db, "codex".into(), "Personal".into(), None, true).unwrap();
    assert_eq!(
        sign_out_using(cfg, db, Some(linked.id.clone()), None, Some(codex_bin.clone())).await.unwrap_err(),
        LINKED_SIGN_OUT
    );
    assert!(!codex_log.exists());
    change(f.accounts.clone(), "owner".into(), Request::Remove { id: linked.id }).await.unwrap();

    // Separate profile runs `codex logout` with CODEX_HOME bound and refreshes DB state.
    let out = sign_out_using(cfg, db, Some(studio.id.clone()), None, Some(codex_bin.clone())).await.unwrap();
    assert_eq!(out, json!({"ok": true}));
    assert!(!marker.exists());
    assert_eq!(lookup(db, &studio.id).unwrap().state, "sign_in");
    let logged = std::fs::read_to_string(&codex_log).unwrap();
    assert!(logged.lines().next() == Some(&format!("logout|{}", studio_dir.display())), "{logged}");

    // Separate Claude profile runs `claude auth logout` with CLAUDE_CONFIG_DIR bound.
    let claude = f.add("claude", "Claude Studio");
    record(db, &claude, status::subject("claude.ai", Some("example"), None)).unwrap();
    let claude_dir = native::profile_dir(&db.data_dir(), &claude.id, false).unwrap();
    let claude_flag = claude_dir.join("signed_in");
    std::fs::write(&claude_flag, "yes").unwrap();
    let claude_bin = f.script(
        "claude",
        &format!(
            r#"if [ "$*" = "auth logout" ]; then
    test "$CLAUDE_CONFIG_DIR" = '{}'
    rm -f "$CLAUDE_CONFIG_DIR/signed_in"
    exit 0
fi
if [ "$*" = "auth status --json" ]; then
    if [ -f "$CLAUDE_CONFIG_DIR/signed_in" ]; then
        printf '{{"loggedIn":true,"authMethod":"claude.ai","configDirectory":"%s","email":"example"}}\n' "$CLAUDE_CONFIG_DIR"
    else
        echo '{{"loggedIn":false}}'
    fi
    exit 0
fi
exit 1"#,
            claude_dir.display()
        ),
    );
    let out = sign_out_using(cfg, db, Some(claude.id.clone()), None, Some(claude_bin)).await.unwrap();
    assert_eq!(out, json!({"ok": true}));
    assert!(!claude_flag.exists());
    assert_eq!(lookup(db, &claude.id).unwrap().state, "sign_in");

    // Computer's own sign-in for codex, claude, and agy runs unmodified logout and updates host status.
    for (agent, logout_cmd, status_cmd, out_msg) in [
        ("codex", "logout", "login status", "Not logged in"),
        ("claude", "auth logout", "auth status --json", r#"{"loggedIn":false}"#),
        ("agy", "logout", "login --status", "not signed in"),
    ] {
        let host_flag = f.path.join(format!("{agent}.host"));
        std::fs::write(&host_flag, "yes").unwrap();
        let bin = f.script(
            &format!("host-{agent}"),
            &format!(
                r#"test -z "${{EVA_API_BEARER_TOKEN-}}"
if [ "$*" = "{logout_cmd}" ]; then
    rm -f '{}'
    exit 0
fi
if [ "$*" = "{status_cmd}" ]; then
    if [ -f '{}' ]; then
        echo '{{"loggedIn":true}}'
        exit 0
    fi
    echo '{out_msg}'
    exit 1
fi
exit 1"#,
                host_flag.display(),
                host_flag.display()
            ),
        );
        host::note(&bin, host::SignIn::Yes);
        let out = sign_out_using(cfg, db, None, Some(agent.into()), Some(bin.clone())).await.unwrap();
        assert_eq!(out, json!({"ok": true}), "{agent}");
        assert!(!host_flag.exists(), "{agent}");
        assert_eq!(host::view_of(agent, &bin)["sign_in"], "signed_out", "{agent}");
    }

    // Owner guard and input validation on the HTTP route.
    let mut owned_cfg = EvaConfig::default();
    owned_cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let guarded = Arc::new(Accounts::new(Arc::new(owned_cfg), db.clone()));
    let mut headers = HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());
    let body = Bytes::from_static(br#"{"action":"sign_out","agent":"codex"}"#);
    assert_eq!(act(State(guarded.clone()), headers.clone(), body).await.status(), StatusCode::FORBIDDEN);
    headers.insert("cf-access-authenticated-user-email", "owner@example.com".parse().unwrap());
    for bad in [
        &br#"{"action":"sign_out"}"#[..],
        br#"{"action":"sign_out","id":"vp_0123456789abcdef0123456789abcdef","agent":"codex"}"#,
        br#"{"action":"sign_out","agent":"omp"}"#,
        br#"{"action":"sign_out","agent":"codex","extra":1}"#,
    ] {
        assert_eq!(act(State(guarded.clone()), headers.clone(), Bytes::from_static(bad)).await.status(), StatusCode::BAD_REQUEST);
    }
}
