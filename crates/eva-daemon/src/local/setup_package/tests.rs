use super::*;
use std::fs;

fn install() -> (tempfile::TempDir, EvaDb, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let path = dir.path().join("agent").join("config.yml");
    (dir, db, path)
}

fn post(
    db: &EvaDb,
    path: &Path,
    package: &Value,
    review: Option<&Value>,
) -> Result<Value, LocalError> {
    let body = json!({"package":package,"apply":review.is_some(),"review":review});
    let request = serde_json::from_value(body).map_err(|_| invalid())?;
    let cfg = omp::Config::read(Some(path.to_owned()))?;
    transfer(db, "test", request, &Package::default(), &cfg)
}

fn export_file(db: &EvaDb, path: &Path, cfg: &EvaConfig) -> Value {
    let file = omp::Config::read(Some(path.to_owned())).unwrap();
    serde_json::to_value(collect(db, inventory(db, cfg).unwrap(), &file).unwrap()).unwrap()
}

fn package() -> Value {
    json!({"format":FORMAT, "omp_work_preset":"fast",
        "omp_presets":[{"name":"fast","model_roles":{"default":"vendor/model:xhigh","plan":"vendor/other:128k",
            "image":"vendor/picture","widget":"vendor/small"},"thinking_level":"auto"}]})
}

#[test]
fn roundtrip_preserves_config_and_only_moves_choices() {
    let (source, db, path) = install();
    let mut cfg = EvaConfig::default();
    let skill = source.path().join("docs");
    fs::create_dir(&skill).unwrap();
    fs::write(skill.join("SKILL.md"), "private notes").unwrap();
    cfg.connectors.skills_dirs = vec![source.path().to_string_lossy().to_string()];
    create_plugin_account_in_dir(
        source.path(),
        CreatePluginAccountInput {
            service: "playwright".into(),
            label: "private label".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let store = eva_mcp::CustomMcpStore::new(source.path());
    store
        .add(eva_mcp::CustomMcpServer::new_http(
            "catalog",
            "private server",
            "https://example.com/tools",
        ))
        .unwrap();
    store.set_enabled("catalog", true).unwrap();
    let conn = db.open_conn().unwrap();
    conn.execute("INSERT INTO agent_profiles(id,label,agent,profile) VALUES('private-id','private','codex','private-path')", []).unwrap();
    conn.execute(
        "INSERT INTO agent_choices(id,preferred,model) VALUES('private-id',1,'demo-model')",
        [],
    )
    .unwrap();
    shared::write_setting(&conn, omp_work::KEY, "fast", "test").unwrap();
    fs::create_dir(path.parent().unwrap()).unwrap();
    fs::write(&path, "other: private\nmodelPresets:\n  fast:\n    modelRoles:\n      default: vendor/model:xhigh\n      plan: vendor/other:128k\n      image: vendor/picture\n      widget: vendor/small\n    defaultThinkingLevel: auto\n    apiKey: private\n").unwrap();
    let p = export_file(&db, &path, &cfg);
    assert_eq!(p["skipped"], 0);
    assert_eq!(p["omp_presets"], package()["omp_presets"]);
    assert_eq!(p["skills"], json!(["docs"]));
    assert_eq!(p["plugins"], json!(["playwright"]));
    assert_eq!(p["mcp"], json!(["catalog"]));
    assert_eq!(p["sign_ins"][0]["agent"], "codex");
    for forbidden in [
        "private",
        "example.com",
        "apiKey",
        "vault",
        "enabled",
        "permission",
    ] {
        assert!(!p.to_string().contains(forbidden));
    }

    let (_dest, other, path) = install();
    fs::create_dir(path.parent().unwrap()).unwrap();
    let original = "other: untouched\r\nmodelPresets:\r\n    local:\r\n      modelRoles:\r\n        default: provider/demo\r\nafter: unchanged\r\n";
    fs::write(&path, original).unwrap();
    let preview = post(&other, &path, &p, None).unwrap();
    assert_eq!(preview["add"].as_array().unwrap().len(), 2);
    assert_eq!(preview["reconnect"].as_array().unwrap().len(), 4);
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(omp_work::saved(&other).unwrap(), "");
    assert!(post(&other, &path, &p, Some(&json!("stale"))).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    assert_eq!(omp_work::saved(&other).unwrap(), "");
    let result = post(&other, &path, &p, Some(&preview["review"])).unwrap();
    assert_eq!(result["applied"], true);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("other: untouched\r\nmodelPresets:\r\n"));
    assert!(text.ends_with(
        "    local:\r\n      modelRoles:\r\n        default: provider/demo\r\nafter: unchanged\r\n"
    ));
    assert_eq!(eva_local::presets::parse_omp_presets(&text).len(), 2);
    assert_eq!(omp_work::saved(&other).unwrap(), "fast");
    assert!(!other.data_dir().join("integrations.json").exists());
    let unchanged = post(&other, &path, &p, None).unwrap();
    assert_eq!(unchanged["add"], json!([]));
    assert_eq!(
        post(&other, &path, &p, Some(&unchanged["review"])).unwrap()["applied"],
        false
    );
}

#[test]
fn import_preserves_flush_sequences_outside_the_preset_map() {
    let (_dir, db, path) = install();
    fs::create_dir(path.parent().unwrap()).unwrap();
    let before = "disabledProviders: # saved by OMP\r\n- demo\r\n- other\r\nmodelPresets:\r\n";
    let after = "  old:\r\n    modelRoles:\r\n      default: sample/local\r\nlabels:\r\n- name: first\r\n  enabled: true\r\n";
    let source = format!("{before}{after}");
    fs::write(&path, &source).unwrap();
    let p = package();
    let preview = post(&db, &path, &p, None).unwrap();
    assert_eq!(preview["add"].as_array().unwrap().len(), 2);
    assert_eq!(fs::read_to_string(&path).unwrap(), source);
    let result = post(&db, &path, &p, Some(&preview["review"])).unwrap();
    assert_eq!(result["applied"], true);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.starts_with(before) && text.ends_with(after));
    assert_eq!(eva_local::presets::parse_omp_presets(&text).len(), 2);
    assert_eq!(post(&db, &path, &p, None).unwrap()["add"], json!([]));
}

#[test]
fn import_never_inserts_into_a_sequence_of_presets_or_a_root_sequence() {
    let (_dir, db, path) = install();
    fs::create_dir(path.parent().unwrap()).unwrap();
    for source in [
        "modelPresets:\n- broken\n",
        "modelPresets:\n  - name: broken\n",
        "- name: example\n",
        "disabledProviders: []\n- demo\n",
        "enabledModels:\n- demo\nmodelPresets:\n- name: broken\n",
    ] {
        fs::write(&path, source).unwrap();
        let p = package();
        let preview = post(&db, &path, &p, None).unwrap();
        assert_eq!(preview["add"], json!([]));
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
    }
}

#[test]
fn export_counts_rejected_choices_without_exposing_their_values() {
    let (_dir, db, path) = install();
    let mut cfg = EvaConfig::default();
    cfg.connectors.skills_dirs.clear();
    fs::create_dir(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        r#"modelPresets:
  coding:
    modelRoles:
      default: "vendor/model" # preferred
    defaultThinkingLevel: 'high' # reason
  private-choice:
    modelRoles:
      default: vendor/other
      customRole: vendor/private
"#,
    )
    .unwrap();
    let account = new_openrouter_sign_in(
        "private/account".into(),
        "vendor/private".into(),
        "auto".into(),
    );
    shared::write_setting(
        &db.open_conn().unwrap(),
        MODEL_ROUTER_PROVIDERS_KEY,
        &[account],
        "test",
    )
    .unwrap();
    let p = export_file(&db, &path, &cfg);
    assert_eq!(p["skipped"], 2);
    assert_eq!(p["models"], json!([]));
    assert_eq!(
        p["omp_presets"],
        json!([{"name":"coding","model_roles":{"default":"vendor/model"},"thinking_level":"high"}])
    );
    assert!(!p.to_string().contains("private"));
    let preview = post(&db, &path, &p, None).unwrap();
    assert_eq!(preview["keep"], json!(["OMP · coding"]));
}

#[test]
fn empty_and_reconnect_only_packages_never_report_changes() {
    let (_dir, db, path) = install();
    for package in [
        json!({"format":FORMAT}),
        json!({"format":FORMAT,"plugins":["docs"]}),
    ] {
        let preview = post(&db, &path, &package, None).unwrap();
        let result = post(&db, &path, &package, Some(&preview["review"])).unwrap();
        assert_eq!(result["applied"], false);
        assert_eq!(result["add"], json!([]));
        assert!(!path.exists());
    }
}

#[test]
fn setup_only_adds_approved_models_on_matching_accounts_and_preserves_defaults() {
    let (_dir, db, path) = install();
    let parent = new_openrouter_sign_in("Team".into(), "vendor/main".into(), "auto".into());
    let conn = db.open_conn().unwrap();
    let mut p = json!({"format":FORMAT, "models":[{"provider":"OpenRouter", "account":"Team",
        "label":"Research","model":"vendor/next","reasoning_effort":"high","defaults":["eva","omp"]}]});
    assert_eq!(post(&db, &path, &p, None).unwrap()["add"], json!([]));
    shared::write_setting(&conn, MODEL_ROUTER_PROVIDERS_KEY, &[&parent], "test").unwrap();
    let mut map = HarnessDefaults::new();
    map.entry("local".into())
        .or_default()
        .insert("omp".into(), parent.defaults_for("omp"));
    shared::write_setting(&conn, HARNESS_DEFAULTS_KEY, &map, "test").unwrap();
    let preview = post(&db, &path, &p, None).unwrap();
    assert_eq!(preview["add"].as_array().unwrap().len(), 2);
    assert_eq!(shared::all(&conn).unwrap().len(), 1);
    p["models"][0]["model"] = json!("vendor/changed");
    assert!(post(&db, &path, &p, Some(&preview["review"])).is_err());
    assert_eq!(shared::all(&conn).unwrap().len(), 1);
    p["models"][0]["model"] = json!("vendor/next");
    post(&db, &path, &p, Some(&preview["review"])).unwrap();
    assert_eq!(provider_default(&db, "omp").unwrap().id, parent.id);
    assert_eq!(provider_default(&db, "eva").unwrap().model, "vendor/next");
    let mut cfg = EvaConfig::default();
    cfg.connectors.skills_dirs.clear();
    let saved = export_file(&db, &path, &cfg);
    assert_eq!(saved["models"][1]["defaults"], json!(["eva"]));
    assert!(!saved.to_string().contains(&parent.id));
    assert!(!saved.to_string().contains(&parent.base_url));
    assert_eq!(post(&db, &path, &saved, None).unwrap()["add"], json!([]));
}

#[test]
fn import_rejects_malformed_or_executable_data_and_does_not_replace_profiles() {
    let (_dir, db, path) = install();
    for field in ["url", "commands", "api_key", "grants", "auth", "version"] {
        let mut p = package();
        p[field] = json!("example");
        assert!(post(&db, &path, &p, None).is_err());
    }
    for selector in [
        "--help",
        "x/y\nflag: true",
        "a/../data",
        "https://example.com",
        "a/sk-demo",
        "a/$(test)",
    ] {
        let mut p = package();
        p["omp_presets"][0]["model_roles"]["default"] = json!(selector);
        assert!(post(&db, &path, &p, None).is_err(), "{selector}");
    }
    let p = package();
    let preview = post(&db, &path, &p, None).unwrap();
    assert!(!path.exists());
    fs::create_dir(path.parent().unwrap()).unwrap();
    for text in [
        "modelPresets: {local: {}}\n",
        "modelPresets:\n  fast: null\n",
        "modelPresets:\n  fast:\n    model: vendor/different\n",
    ] {
        fs::write(&path, text).unwrap();
        assert_eq!(post(&db, &path, &p, None).unwrap()["add"], json!([]));
        assert!(post(&db, &path, &p, Some(&preview["review"])).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    fs::write(&path, "modelPresets: {}\nafter: unchanged\n").unwrap();
    let preview = post(&db, &path, &p, None).unwrap();
    post(&db, &path, &p, Some(&preview["review"])).unwrap();
    let text = fs::read_to_string(path).unwrap();
    assert!(text.starts_with("modelPresets:\n  \"fast\":"));
    assert!(text.ends_with("after: unchanged\n"));
}

#[tokio::test]
async fn setup_export_and_import_require_the_owner() {
    let (_dir, db, _) = install();
    let mut cfg = EvaConfig::default();
    cfg.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    let cfg = Arc::new(cfg);
    let state = LocalState {
        provider: Arc::new(RealLocalProvider::new(cfg.clone())),
        cfg,
        db: Some(db),
    };
    assert_eq!(
        export(State(state.clone()), HeaderMap::new())
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        import(State(state), HeaderMap::new(), Bytes::from_static(b"{}"))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn setup_routes_preview_apply_and_reexport_with_an_isolated_omp_profile() {
    let (_dir, db, path) = install();
    let mut cfg = EvaConfig::default();
    cfg.connectors.skills_dirs.clear();
    let cfg = Arc::new(cfg);
    let mut host = RealLocalProvider::with_data_dir(cfg.clone(), db.data_dir());
    host.omp_config = Some(path.clone());
    let app: Router = routes_with_provider_and_db(cfg, Arc::new(host), Some(db));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/api/local/setup-package",
        listener.local_addr().unwrap()
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    tokio::task::spawn_blocking(move || {
        let post = |body: Value| {
            ureq::post(&url)
                .send_json(body)
                .unwrap()
                .into_json::<Value>()
                .unwrap()
        };
        let mut request = json!({"package":package(), "apply":false});
        let preview = post(request.clone());
        assert_eq!(preview["applied"], false);
        assert!(!path.exists());
        request["apply"] = json!(true);
        request["review"] = preview["review"].clone();
        assert_eq!(post(request)["applied"], true);
        assert!(path.exists());
        let response = ureq::get(&url).call().unwrap();
        assert_eq!(response.header("cache-control"), Some("no-store"));
        let saved = response.into_json::<Value>().unwrap();
        assert_eq!(saved["omp_presets"], package()["omp_presets"]);
        assert_eq!(saved["omp_work_preset"], "fast");
        assert_eq!(post(json!({"package": saved}))["add"], json!([]));
    })
    .await
    .unwrap();
    server.abort();
}
