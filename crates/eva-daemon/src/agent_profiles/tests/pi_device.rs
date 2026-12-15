use super::*;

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
    tokio::time::timeout(Duration::from_secs(5), async {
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
        assert_eq!(selected.pi_model(), Some("sample"));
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
        tokio::time::timeout(Duration::from_secs(3), async {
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
