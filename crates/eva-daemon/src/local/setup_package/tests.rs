use super::*;
use std::fs;

fn install() -> (tempfile::TempDir, EvaDb, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
    let path = dir.path().join("agent").join("config.yml");
    (dir, db, path)
}

/// OMP providers that work on the test computer.
fn providers() -> omp::Providers {
    omp::Providers::Listed(["vendor", "provider"].map(String::from).into())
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
    transfer(db, "test", request, &Package::default(), &cfg, &providers())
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

fn lane_config(project: &str) -> EvaConfig {
    let text = format!(
        r#"[[lanes]]
id = "studio"
label = "Studio server"
kind = "openai"
base_url = "http://192.0.2.10:8080/v1"
api_key = "made-up-key"
model = "demo-local"

[[lanes]]
id = "cloud"
label = "Cloud model"
kind = "vertex"
project_id = "{project}"
model = "gemini-demo"
thinking_level = "high"
"#
    );
    let mut cfg = crate::config::load_config_str(&text).unwrap();
    cfg.connectors.skills_dirs.clear();
    cfg.chat_engine = ChatEngine::Omp;
    cfg
}

fn add_agent(conn: &Connection, id: &str, name: &str, options: &Value) {
    conn.execute(
        "INSERT INTO dots(id,name,role,capability,model_tier,instructions,updated_at)
         VALUES(?1,?2,'Assistant','orchestrator','tier0_local_gpu','','2026-01-01')",
        [id, name],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_settings(dot_id,revision,profile_id,custom,archived,options) VALUES(?1,1,?1,1,0,?2)",
        [id, &options.to_string()],
    )
    .unwrap();
}

fn add_vertex(conn: &Connection, project: &str) -> String {
    let id = format!("adc_{}", Uuid::new_v4().simple());
    conn.execute(
        "INSERT INTO vertex_targets(id,project,location,model,effort) VALUES(?1,?2,'global','gemini-demo','max')",
        [&id, project],
    )
    .unwrap();
    id
}

fn contains(rows: &Value, part: &str) -> bool {
    rows.as_array().unwrap().iter().any(|row| row.as_str().unwrap().contains(part))
}

#[test]
fn moves_agent_models_and_names_what_each_other_model_still_needs() {
    let (_dir, db, path) = install();
    let conn = db.open_conn().unwrap();
    let vertex = add_vertex(&conn, "source-project");
    let team = new_openrouter_sign_in("Team".into(), "vendor/main".into(), "high".into());
    shared::write_setting(&conn, MODEL_ROUTER_PROVIDERS_KEY, &[&team], "test").unwrap();
    add_agent(&conn, "agent-research", "Research", &json!({
        "model":{"engine":"harness","model":format!("lane:{vertex}")},
        "fallbacks":[{"engine":"harness","profile":team.connection_id()}],
        "worker_model":{"engine":"harness","model":"lane:studio"}
    }));
    add_agent(&conn, "agent-plain", "Plain", &json!({}));
    fs::create_dir(path.parent().unwrap()).unwrap();
    fs::write(&path, "modelRoles:\n  default: vendor/main\n  smol: vendor/small\n  apiKey: private\ndefaultThinkingLevel: high\n").unwrap();

    let p = export_file(&db, &path, &lane_config("source-project"));
    assert_eq!(p["skipped"], 0);
    assert_eq!(p["lanes"].as_array().unwrap().len(), 2);
    assert_eq!(p["native_default"], "studio");
    assert_eq!(p["chat_engine"], "omp");
    assert_eq!(p["vertex_models"], json!([{"location":"global","model":"gemini-demo","effort":"max"}]));
    assert_eq!(p["omp_default_roles"], json!({"model_roles":{"default":"vendor/main","smol":"vendor/small"},"thinking_level":"high"}));
    assert_eq!(p["agent_routes"].as_array().unwrap().len(), 1);
    for forbidden in ["192.0.2.10", "source-project", "made-up-key", "apiKey", "private", &vertex, &team.id] {
        assert!(!p.to_string().contains(forbidden), "{forbidden}");
    }

    // Nothing matches on an empty computer. Every row says what is missing.
    let (_dest, other, path) = install();
    let conn = other.open_conn().unwrap();
    let import = |review: Option<&Value>| {
        let body = json!({"package":p,"apply":review.is_some(),"review":review});
        let file = omp::Config::read(Some(path.clone())).unwrap();
        let local = inventory(&other, &lane_config("other-project")).unwrap();
        transfer(&other, "test", serde_json::from_value(body).unwrap(), &local, &file, &providers()).unwrap()
    };
    let empty = post(&other, &path, &p, None).unwrap();
    for part in [
        "Studio server · demo-local · needs its server address and key",
        "Cloud model · gemini-demo (high) · needs your Google Cloud project or API key",
        "Google Vertex · global · gemini-demo (max) · needs your Google Cloud project or API key",
        "Account · Team · vendor/main (OpenRouter) · add it in Models, then import again",
        "Agent · Research",
        "create this agent in Agents first",
        "Chat agent · OMP",
        "answers first with Studio server · choose it in Models",
    ] {
        assert!(contains(&empty["reconnect"], part), "{part}: {empty}");
    }
    assert_eq!(empty["add"].as_array().unwrap().len(), 1, "{empty}");

    // The same models under other IDs and another project are enough for the agent.
    add_agent(&conn, "agent-r2", "research", &json!({"style":"concise"}));
    let known = import(None);
    assert!(contains(&known["reconnect"], "add gemini-demo with Google Vertex in Models first"), "{known}");
    let vertex = add_vertex(&conn, "other-project");
    let account = new_openrouter_sign_in("Team".into(), "vendor/main".into(), "high".into());
    shared::write_setting(&conn, MODEL_ROUTER_PROVIDERS_KEY, &[&account], "test").unwrap();
    let preview = import(None);
    assert!(contains(&preview["add"], "Agent · Research"), "{preview}");
    assert!(contains(&preview["keep"], "Studio server"), "{preview}");
    assert_eq!(import(Some(&preview["review"]))["applied"], true);
    let saved = crate::agent_spaces::load(&other, "agent-r2").unwrap().unwrap();
    assert_eq!(saved.revision, 2);
    let options = serde_json::to_value(saved.options).unwrap();
    assert_eq!(options["model"]["model"], format!("lane:{vertex}"));
    assert_eq!(options["fallbacks"][0]["profile"], account.connection_id());
    assert_eq!(options["worker_model"]["model"], "lane:studio");
    assert_eq!(options["style"], "concise");
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text, "modelRoles:\n  default: \"vendor/main\"\n  smol: \"vendor/small\"\ndefaultThinkingLevel: \"high\"\n");
    let again = import(None);
    assert_eq!(again["add"], json!([]), "{again}");

    // A choice made here is never replaced.
    conn.execute("UPDATE agent_settings SET options=?1 WHERE dot_id='agent-r2'",
        [json!({"model":{"engine":"omp","model":"vendor/other"}}).to_string()]).unwrap();
    fs::write(&path, "modelRoles:\n  default: vendor/other\n").unwrap();
    let changed = import(None);
    assert_eq!(changed["add"], json!([]));
    assert!(contains(&changed["reconnect"], "this agent already has other models"));
    assert!(contains(&changed["reconnect"], "OMP already uses other default models here"));
}

#[test]
fn preview_names_the_omp_providers_that_do_not_work_here() {
    let (_dir, db, path) = install();
    let p = json!({"format":FORMAT, "omp_presets":[
        {"name":"one","model_roles":{"default":"openai-codex/demo","plan":"openai-codex/other"}},
        {"name":"two","model_roles":{"default":"openai-codex/demo","smol":"vendor/small"}},
        {"name":"three","model_roles":{"default":"demo-gateway/model"}},
    ]});
    let preview = |here: omp::Providers| {
        let request = serde_json::from_value(json!({"package":p})).unwrap();
        let file = omp::Config::read(Some(path.clone())).unwrap();
        transfer(&db, "test", request, &Package::default(), &file, &here).unwrap()
    };
    assert_eq!(preview(providers())["reconnect"], json!([
        "OMP provider · demo-gateway · used by 1 choice. Sign in to it in OMP, or add it to OMP's models file",
        "OMP provider · openai-codex · used by 2 choices. Sign in to it in OMP, or add it to OMP's models file",
    ]));
    assert_eq!(preview(omp::Providers::NotInstalled)["reconnect"], json!([
        "OMP · not installed on this computer. Install it, then sign in to demo-gateway, openai-codex, vendor",
    ]));
    let unknown = preview(omp::Providers::Unknown);
    assert_eq!(unknown["reconnect"], json!([
        "OMP providers · not checked. Check these in OMP: demo-gateway, openai-codex, vendor",
    ]));
    // A warning never blocks the presets themselves.
    assert_eq!(unknown["add"].as_array().unwrap().len(), 3);
}

#[test]
fn new_fields_refuse_addresses_projects_and_unknown_agents() {
    let (_dir, db, path) = install();
    let lane = json!({"id":"studio","label":"Studio","kind":"openai","model":"demo"});
    let ok = json!({"format":FORMAT, "lanes":[lane], "native_default":"studio",
        "agent_routes":[{"agent":"Research","main":{"engine":"omp","model":"vendor/main"}}]});
    assert!(post(&db, &path, &ok, None).is_ok());
    for (pointer, value) in [
        ("/lanes/0/base_url", json!("http://192.0.2.10/v1")),
        ("/lanes/0/api_key", json!("made-up-key")),
        ("/lanes/0/kind", json!("shell")),
        ("/lanes/0/label", json!("http://192.0.2.10")),
        ("/native_default", json!("elsewhere")),
        ("/chat_engine", json!("shell")),
        ("/vertex_models", json!([{"project":"demo-project","location":"global","model":"gemini-demo"}])),
        ("/vertex_models", json!([{"location":"global","model":"demo"}])),
        ("/agent_routes/0/main/engine", json!("shell")),
        ("/agent_routes/0/main/profile", json!("shared:demo")),
        ("/agent_routes/0/main/model", json!("https://example.com")),
        ("/agent_routes/0/tools", json!([])),
        ("/omp_default_roles", json!({"model_roles":{"default":"https://example.com"}})),
        ("/omp_default_roles", json!({"model_roles":{"default":"vendor/main"},"apiKey":"made-up-key"})),
    ] {
        let mut p = ok.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        p.pointer_mut(parent).unwrap()[key] = value;
        assert!(post(&db, &path, &p, None).is_err(), "{pointer}");
    }
}

#[test]
fn a_file_never_leaves_a_model_out_silently_or_names_the_wrong_first_one() {
    let (_dir, db, path) = install();
    let export = |label: &str, id: &str| {
        let text = format!(
            "[[lanes]]\nid = {id:?}\nlabel = {label:?}\nkind = \"openai\"\nbase_url = \"http://192.0.2.10:8080/v1\"\nmodel = \"demo-first\"\n\n\
             [[lanes]]\nid = \"second\"\nlabel = \"Second\"\nkind = \"openai\"\nbase_url = \"http://192.0.2.10:8081/v1\"\nmodel = \"demo-second\"\n"
        );
        let mut cfg = crate::config::load_config_str(&text).unwrap();
        cfg.connectors.skills_dirs.clear();
        export_file(&db, &path, &cfg)
    };
    for label in ["Eva's cloud: Neon", "GPU box / big", "http://192.0.2.10:8080"] {
        let p = export(label, "studio");
        assert_eq!(p["skipped"], 0, "{label}");
        assert_eq!(p["native_default"], "studio");
        assert_eq!(p["lanes"][0]["label"], "studio");
        assert_eq!(p["lanes"][0]["model"], "demo-first");
        assert_eq!(p["lanes"][1]["label"], "Second");
        assert!(!p.to_string().contains("192.0.2.10"));
        assert!(post(&db, &path, &p, None).is_ok());
    }
    assert_eq!(export("Studio server", "studio")["lanes"][0]["label"], "Studio server");
    // An ID with other characters cannot be named, so the file says that one is missing.
    let p = export("Studio server", "studio/a");
    assert_eq!(p["skipped"], 1);
    assert_eq!(p["lanes"].as_array().unwrap().len(), 1);
    assert!(p.get("native_default").is_none_or(|v| v == ""));
}

#[test]
fn import_says_when_a_service_does_not_take_the_effort_of_a_model() {
    let (_dir, db, path) = install();
    let mut account = new_openrouter_sign_in("Team".into(), "demo-main".into(), "auto".into());
    account.provider = "openai_compat".into();
    account.base_url = super::super::XAI_API_BASE.into();
    shared::write_setting(&db.open_conn().unwrap(), MODEL_ROUTER_PROVIDERS_KEY, &[account], "test").unwrap();
    let p = json!({"format":FORMAT, "models":[{"provider":"xAI", "account":"Team",
        "label":"Research","model":"demo-next","reasoning_effort":"max","defaults":[]}]});
    let preview = post(&db, &path, &p, None).unwrap();
    assert_eq!(preview["add"], json!([]));
    assert_eq!(preview["reconnect"], json!(["Check effort · xAI · Team · Research · demo-next (max)"]));
}

#[test]
fn export_keeps_google_key_and_service_account_file_paths_and_secrets_local() {
    let (dir, db, path) = install();
    let key_file = dir.path().join("private-vertex-key.txt");
    let sa_file = dir.path().join("private-sa-account.json");
    let key_secret = "made-up-export-key-secret-112233";
    let sa_secret = "sample-account-value-for-export-must-never-appear";
    fs::write(&key_file, format!("{key_secret}\n")).unwrap();
    fs::write(
        &sa_file,
        format!(r#"{{"type":"service_account","project_id":"demo-export-proj","private_key":"{sa_secret}"}}"#),
    )
    .unwrap();
    let toml_text = format!(
        "[[lanes]]\nid = \"g-key\"\nlabel = \"Gemini Key\"\nkind = \"vertex\"\nmodel = \"gemini-4-neon\"\napi_key_file = {}\n\n\
         [[lanes]]\nid = \"g-sa\"\nlabel = \"Gemini SA\"\nkind = \"vertex\"\nproject_id = \"demo-export-proj\"\nmodel = \"gemini-4-carbon\"\ncredentials_file = {}\n",
        toml::Value::String(key_file.to_string_lossy().to_string()),
        toml::Value::String(sa_file.to_string_lossy().to_string()),
    );
    let mut cfg = crate::config::load_config_str(&toml_text).unwrap();
    cfg.connectors.skills_dirs.clear();
    cfg.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());

    let exported = export_file(&db, &path, &cfg);
    let serialized = exported.to_string();
    for forbidden in [
        key_secret,
        sa_secret,
        "private-vertex-key.txt",
        "private-sa-account.json",
        "api_key_file",
        "credentials_file",
        "demo-export-proj",
    ] {
        assert!(!serialized.contains(forbidden), "exported setup package leaked {forbidden}: {serialized}");
    }
    assert_eq!(exported["lanes"].as_array().unwrap().len(), 2);
}
