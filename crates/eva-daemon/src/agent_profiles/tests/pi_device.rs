use super::*;

#[test]
fn upgraded_pi_profiles_keep_their_name_and_codex_provider_only() {
    let c = Connection::open_in_memory().unwrap();
    c.execute_batch(
        "CREATE TABLE agent_profiles(
         id TEXT PRIMARY KEY, label TEXT, agent TEXT, profile TEXT, fingerprint BLOB,
         state TEXT, checked_at TEXT, existing INTEGER, omp_chatgpt INTEGER);
         INSERT INTO agent_profiles VALUES('vp_0123456789abcdef0123456789abcdef',
         'Client project','pi',NULL,X'00','ready',NULL,0,0);",
    )
    .unwrap();
    init(&c).unwrap();
    init(&c).unwrap();
    let id = "vp_0123456789abcdef0123456789abcdef";
    let row = lookup_in(&c, id).unwrap();
    assert_eq!(row.label, "Client project");
    assert_eq!(pi::provider(&row), "openai-codex");
    c.execute("UPDATE agent_profiles SET pi_provider='unknown'", [])
        .unwrap();
    assert!(lookup_in(&c, id).is_err());
}

// Synthetic terminal only. No account files, network or actual sign-in.
const FAKE: &str = r#"
test "$1" = "--agent-dir" && test "$2" = "$PI_CODING_AGENT_DIR"
test "$PI_OFFLINE" = 1 && test "$HOME" = "$TMPDIR"
test "$(pwd -P)" = "$(cd "$HOME" && pwd -P)"
test "$HOME" != "$2"
test -z "${OPENAI_API_KEY-}${CODEX_HOME-}${EVA_HOME-}${NODE_OPTIONS-}${HTTP_PROXY-}"
shift 2
case "$*" in
    --version) echo 1.10.0 ;;
    'auth login openai-codex --no-browser')
        test -t 0 && test -t 1 || exit 8
        printf '%s\n' "$PI_CODING_AGENT_DIR" >> "$0.profiles"
        echo 'Select OpenAI Codex login method: Device code login (headless)'
        echo 'Open https://auth.openai.com/codex/device and enter code: TEST-1234'
        echo 'Waiting for authentication...'
        sleep 0.1
        ;;
    'auth check --provider openai-codex --json')
        echo '{"status":"ready","provider":"openai-codex","authType":"oauth"}'
        ;;
    *'--no-tools --no-mcp --list-models openai-codex')
        echo 'provider      model    context  max-out  thinking images'
        echo 'openai-codex  sample   64K      8K       yes      yes'
        ;;
    *) exit 9 ;;
esac
"#;

async fn finish(accounts: &Accounts, request: &str) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            let result = codex::progress(accounts, "owner", request, false)?;
            if result["state"] != "pending" {
                return Ok(result);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn pi_device_owner_only_requires_a_new_private_profile_and_explicit_model() {
    let f = Scratch::new();
    let a = &f.accounts;
    let db = &a.db;
    let bin = f.script("pi", FAKE);
    assert!(register(db, "pi".into(), "One".into(), None, true).is_err());
    assert!(register(db, "pi".into(), "One".into(), Some("test".into()), false).is_err());
    assert!(serde_json::from_value::<Request>(
        json!({"action":"add","label":"One","agent":"pi","settings":{}})
    )
    .is_err());
    let mut folders = Vec::new();
    for label in ["One", "Two"] {
        let row = f.add("pi", label);
        folders.push(native::profile_dir(&db.data_dir(), &row.id, false).unwrap());
        assert!(status::probe(db, &row, &bin).await.is_err());
        assert_eq!(
            codex::begin_using(a.clone(), "owner", &row.id, "browser", Some(bin.clone()))
                .await
                .unwrap_err(),
            INVALID
        );
        let start = codex::begin_using(a.clone(), "owner", &row.id, "device", Some(bin.clone()))
            .await
            .unwrap();
        assert_eq!(start["method"], "device");
        assert_eq!(start["user_code"], "TEST-1234");
        let id = start["request_id"].as_str().unwrap();
        assert_eq!(
            codex::progress(a, "another", id, true).unwrap_err(),
            EXPIRED
        );
        assert_eq!(
            codex::progress(a, "another", id, false).unwrap_err(),
            EXPIRED
        );
        assert_eq!(finish(a, id).await.unwrap()["state"], "complete");
        assert_eq!(codex::progress(a, "owner", id, false).unwrap_err(), EXPIRED);
        let report = a.describe().await.unwrap();
        let row = lookup(db, &row.id).unwrap();
        assert_eq!(row.state, "ready");
        assert!(row.fingerprint.is_some());
        let profile = row.public(&a.cfg, db).unwrap();
        assert_eq!(profile["provider"], "openai-codex");
        assert_eq!(profile["can_sign_in"], false);
        assert_eq!(profile["chat_allowed"], false);
        assert_eq!(profile["model"], "");
        assert!(set_preferred_profile(db, &row.id, "owner").is_err());
        for omitted in [
            id,
            "TEST-1234",
            "auth.openai.com",
            "Waiting for authentication",
        ] {
            assert!(!report.to_string().contains(omitted));
        }
        assert_eq!(
            codex::begin_using(a.clone(), "owner", &row.id, "device", Some(bin.clone()))
                .await
                .unwrap_err(),
            INVALID
        );
        assert_eq!(pi::models(db, &row, &bin).await.unwrap(), ["sample"]);
        assert!(acquire(&a.cfg, db, &row.id, "pi", Some(bin.clone()))
            .await
            .is_err());
        conn(db)
            .unwrap()
            .execute(
                "INSERT INTO agent_choices(id,model) VALUES(?1,'absent')",
                [&row.id],
            )
            .unwrap();
        assert!(acquire(&a.cfg, db, &row.id, "pi", Some(bin.clone()))
            .await
            .is_err());
        conn(db)
            .unwrap()
            .execute(
                "UPDATE agent_choices SET model='sample' WHERE id=?1",
                [&row.id],
            )
            .unwrap();
        let reopened = EvaDb::open(f.path.join("eva.db")).unwrap();
        let selected = acquire(&a.cfg, &reopened, &row.id, "pi", Some(bin.clone()))
            .await
            .unwrap();
        assert_eq!(selected.pi_route(), Some(("openai-codex", "sample")));
        assert!(acquire(&a.cfg, db, &row.id, "codex", Some(bin.clone()))
            .await
            .is_err());
        assert!(acquire(&a.cfg, db, &row.id, "omp", Some(bin.clone()))
            .await
            .is_err());
        assert!(Lease::claim(db, &row.id, true).is_err());
    }
    assert_ne!(folders[0], folders[1]);
    let log = std::fs::read_to_string(bin.with_extension("profiles")).unwrap();
    assert_eq!(log.lines().map(PathBuf::from).collect::<Vec<_>>(), folders);
}

#[tokio::test]
async fn pi_device_expiry_and_cancel_never_adopt_an_unconfirmed_login() {
    let f = Scratch::new();
    let a = &f.accounts;
    let bin = f.script("pi", &FAKE.replace("sleep 0.1", "exec sleep 20"));
    for cancel in [true, false] {
        let row = f.add("pi", if cancel { "Cancel" } else { "Expire" });
        let start = codex::begin_using(a.clone(), "owner", &row.id, "device", Some(bin.clone()))
            .await
            .unwrap();
        let id = start["request_id"].as_str().unwrap();
        assert_eq!(
            codex::progress(a, "owner", id, false).unwrap()["state"],
            "pending"
        );
        assert!(in_use(&a.db, &row.id));
        if cancel {
            assert_eq!(
                codex::progress(a, "owner", id, true).unwrap()["state"],
                "cancelled"
            );
        } else {
            codex::expire(a, id);
            assert_eq!(codex::progress(a, "owner", id, false).unwrap_err(), EXPIRED);
        }
        tokio::time::timeout(Duration::from_secs(60), async {
            while in_use(&a.db, &row.id) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let saved = lookup(&a.db, &row.id).unwrap();
        assert!(saved.fingerprint.is_none());
        assert!(status::probe(&a.db, &saved, &bin).await.is_err());
        assert_eq!(codex::progress(a, "owner", id, false).unwrap_err(), EXPIRED);
    }
}

#[tokio::test]
async fn pi_rejects_other_formats_links_providers_api_accounts_and_custom_settings() {
    let f = Scratch::new();
    let a = &f.accounts;
    let db = &a.db;
    let row = f.add("pi", "Test");
    let start = |bin| codex::begin_using(a.clone(), "owner", &row.id, "device", Some(bin));
    for (from, to) in [
        ("1.10.0", "1.9.9"),
        ("auth.openai.com", "example.com"),
        ("codex/device", "codex/device?invalid=1"),
        ("TEST-1234", "test code"),
        ("sleep 0.1", "exit 4"),
        ("oauth", "api_key"),
        ("ready", "not_ready"),
        (r#""provider":"openai-codex""#, r#""provider":"openai""#),
        (
            r#""authType":"oauth""#,
            r#""authType":"oauth","extra":"untrusted""#,
        ),
    ] {
        let bin = f.script("pi", &FAKE.replace(from, to));
        let result = start(bin).await;
        if let Ok(prompt) = result {
            assert!(finish(a, prompt["request_id"].as_str().unwrap())
                .await
                .is_err());
        }
        assert!(lookup(db, &row.id).unwrap().fingerprint.is_none(), "{to}");
    }
    for model in ["", "--host", "sample:high", "provider/model", "sample\n"] {
        assert!(!pi::valid_model(model));
    }
    let bin = f.script("pi", &FAKE.replace("openai-codex  sample", "other  sample"));
    assert!(pi::models(db, &row, &bin).await.is_err());
    let dir = native::profile_dir(&db.data_dir(), &row.id, false).unwrap();
    for file in ["settings.json", "models.json", "mcp.json"] {
        std::fs::write(dir.join(file), "{}").unwrap();
        assert_eq!(start(bin.clone()).await.unwrap_err(), pi::PRIVATE);
        std::fs::remove_file(dir.join(file)).unwrap();
    }
    std::os::unix::fs::symlink(&bin, dir.join("models-store.json")).unwrap();
    assert_eq!(start(bin.clone()).await.unwrap_err(), pi::PRIVATE);
}

// Public device challenge shapes from Pi 1.10.0. No provider is contacted.
fn plan_cli(provider: &str, page: &str) -> String {
    FAKE.replace("openai-codex", provider)
        .replace(
            "        echo 'Select OpenAI Codex login method: Device code login (headless)'\n",
            "",
        )
        .replace("https://auth.openai.com/codex/device", page)
}

#[tokio::test]
async fn pi_device_providers_keep_separate_logins_models_and_disconnects_across_restarts() {
    let f = Scratch::new();
    let a = &f.accounts;
    let db = &a.db;
    let mut ids = Vec::new();
    for (provider, source, billing) in [
        (
            "xai",
            "https://accounts.x.ai/oauth2/device",
            "xAI plan via Pi",
        ),
        (
            "kimi-coding",
            "https://www.kimi.com/code",
            "Kimi Code via Pi",
        ),
    ] {
        let added = change(
            a.clone(),
            "owner".into(),
            serde_json::from_value(json!({
                "action":"add", "label":provider, "agent":"pi", "provider":provider
            }))
            .unwrap(),
        )
        .await
        .unwrap();
        let id = added["profile"]["id"].as_str().unwrap();
        assert_eq!(added["profile"]["provider"], provider);
        assert_eq!(added["profile"]["billing"], billing);
        ids.push(id.to_owned());
        let script = plan_cli(provider, &format!("{source}?user_code=TEST-1234"));
        let bin = f.script(provider, &script);
        let start = codex::begin_using(a.clone(), "owner", id, "device", Some(bin.clone()))
            .await
            .unwrap();
        assert_eq!(start["url"], source);
        assert_eq!(start["user_code"], "TEST-1234");
        let flow = start["request_id"].as_str().unwrap();
        assert_eq!(
            codex::progress(a, "another", flow, false).unwrap_err(),
            EXPIRED
        );
        assert_eq!(finish(a, flow).await.unwrap()["state"], "complete");
        assert!(
            codex::begin_using(a.clone(), "owner", id, "device", Some(bin.clone()))
                .await
                .is_err()
        );
        let row = lookup(db, id).unwrap();
        assert_eq!(pi::models(db, &row, &bin).await.unwrap(), ["sample"]);
        assert!(acquire(&a.cfg, db, id, "pi", Some(bin.clone()))
            .await
            .is_err());
        conn(db)
            .unwrap()
            .execute(
                "INSERT INTO agent_choices(id,model) VALUES(?1,'sample')",
                [id],
            )
            .unwrap();
        let reopened = EvaDb::open(f.path.join("eva.db")).unwrap();
        let selected = acquire(&a.cfg, &reopened, id, "pi", Some(bin.clone()))
            .await
            .unwrap();
        assert_eq!(selected.pi_route(), Some((provider, "sample")));
        let mut cmd = Command::new(&bin);
        selected.bind(&mut cmd).unwrap();
        let args = cmd
            .get_args()
            .skip(2)
            .map(|s| s.to_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            args,
            [
                "--provider",
                provider,
                "--model",
                "sample",
                "--no-tools",
                "--no-mcp"
            ]
        );
        assert!(cmd
            .get_envs()
            .all(|(k, _)| !matches!(k.to_str(), Some("KIMI_API_KEY" | "XAI_API_KEY"))));
        let folder = native::profile_dir(&db.data_dir(), id, false).unwrap();
        assert_eq!(
            std::fs::read_to_string(bin.with_extension("profiles"))
                .unwrap()
                .trim(),
            folder.to_str().unwrap()
        );
        drop(selected);
        // An account on the wrong provider, an API credential, or a stale
        // catalogue can never make a named subscription usable.
        for bad in [
            script.replace(
                &format!(r#""provider":"{provider}""#),
                r#""provider":"openai-codex""#,
            ),
            script.replace("oauth", "api_key"),
            script.replace(&format!("{provider}  sample"), "openai-codex  sample"),
            script.replace("sample   64K", "other    64K"),
        ] {
            let invalid = f.script("pi-invalid", &bad);
            assert!(acquire(&a.cfg, &reopened, id, "pi", Some(invalid))
                .await
                .is_err());
            // A failed status requires the owner's Check before a new turn.
            let saved = lookup(&reopened, id).unwrap();
            let result = status::probe(&reopened, &saved, &bin).await;
            record(&reopened, &saved, result).unwrap();
        }
        let restored = acquire(&a.cfg, &reopened, id, "pi", Some(bin))
            .await
            .unwrap();
        assert_eq!(restored.pi_route(), Some((provider, "sample")));
    }
    assert_ne!(ids[0], ids[1]);
    let first = &ids[0];
    change(
        a.clone(),
        "owner".into(),
        Request::Remove { id: first.clone() },
    )
    .await
    .unwrap();
    let reopened = EvaDb::open(f.path.join("eva.db")).unwrap();
    assert!(lookup(&reopened, first).is_err());
    assert_eq!(
        choice(&conn(&reopened).unwrap(), first).unwrap(),
        (String::new(), false)
    );
    assert!(native::profile_dir(&reopened.data_dir(), first, false).is_ok());
    let remaining = lookup(&reopened, &ids[1]).unwrap();
    assert_eq!(pi::provider(&remaining), "kimi-coding");
    assert_eq!(remaining.state, "ready");
}

#[tokio::test]
async fn pi_rejects_unoffered_providers_and_mismatched_device_challenges() {
    let f = Scratch::new();
    let a = &f.accounts;
    for (agent, provider) in [
        ("pi", "unknown"),
        ("pi", "openai"),
        ("pi", "--provider"),
        ("codex", "xai"),
        ("omp", "kimi-coding"),
    ] {
        assert!(register_provider(
            &a.db,
            agent.into(),
            "Test".into(),
            None,
            false,
            Some(provider.into())
        )
        .is_err());
    }
    for (provider, source, other) in [
        (
            "xai",
            "https://accounts.x.ai/oauth2/device",
            "https://www.kimi.com/code",
        ),
        (
            "kimi-coding",
            "https://www.kimi.com/code",
            "https://accounts.x.ai/oauth2/device",
        ),
    ] {
        let row = register_provider(
            &a.db,
            "pi".into(),
            provider.into(),
            None,
            false,
            Some(provider.into()),
        )
        .unwrap();
        for address in [
            other.to_owned(),
            format!("{source}/extra"),
            format!("{source}?user_code=WRONG"),
            format!("{source}?user_code=TEST-1234&another=value"),
            source.replace("https:", "http:"),
        ] {
            let bin = f.script("pi-invalid", &plan_cli(provider, &address));
            assert!(
                codex::begin_using(a.clone(), "owner", &row.id, "device", Some(bin))
                    .await
                    .is_err()
            );
        }
        let bin = f.script(
            "pi-cancel",
            &plan_cli(provider, source).replace("sleep 0.1", "sleep 1"),
        );
        let start = codex::begin_using(a.clone(), "owner", &row.id, "device", Some(bin.clone()))
            .await
            .unwrap();
        let flow = start["request_id"].as_str().unwrap();
        assert_eq!(
            codex::progress(a, "owner", flow, true).unwrap()["state"],
            "cancelled"
        );
        assert!(status::probe(&a.db, &row, &bin).await.is_err());
        assert!(lookup(&a.db, &row.id).unwrap().fingerprint.is_none());
    }
}
