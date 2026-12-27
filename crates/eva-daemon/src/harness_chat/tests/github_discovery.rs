use super::*;
use eva_plugins::access::Access;

struct GithubFixture(String);

impl PluginLoader for GithubFixture {
    fn list_candidates(&self, selection: &PluginSelection) -> Vec<PluginCandidate> {
        assert!(selection.allows_account("fixture"));
        vec![PluginCandidate {
            key: "github-2".into(),
            plugin_name: "GitHub".into(),
            account_id: "fixture".into(),
            consent: PluginConsent::default(),
            eva_enabled: true,
            catalogue_line: "github-2: GitHub repositories.".into(),
            reader_hint: None,
            setup_guidance: vec![],
            my_chrome: false,
            with_key: false,
        }]
    }

    fn app(&self, account: &PluginCandidate) -> Result<App, eva_plugins::Error> {
        let mut app = App::custom(&account.plugin_name);
        app.account.access = Access::reading();
        Ok(app)
    }

    fn build_mcp_config(&self, id: &str) -> Result<PluginConfig, eva_plugins::Error> {
        assert_eq!(id, "fixture");
        Ok(PluginConfig {
            id: "github".into(),
            summary: "Synthetic catalogue".into(),
            known_tool_count: None,
            transport: TransportConfig::Http {
                url: self.0.clone(),
                headers: BTreeMap::new(),
                secret_headers: BTreeMap::new(),
            },
            timeouts: Timeouts::default(),
            limits: Limits::default(),
            hidden: Vec::new(),
        })
    }
}

#[tokio::test]
async fn github_native_uses_advertised_tools_and_ranks_before_truncation() {
    use axum::{routing::post, Json, Router};
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let app = Router::new().route("/", post(move |Json(req): Json<Value>| {
        let seen = seen.clone();
        async move {
            let result = match req["method"].as_str().unwrap() {
                "initialize" => json!({"protocolVersion":req["params"]["protocolVersion"],"capabilities":{"tools":{}}}),
                "notifications/initialized" => json!({}),
                "tools/list" if req["params"]["cursor"].is_null() => {
                    let noise: Vec<_> = (0..100).map(|i|json!({"name":format!("other_{i}"),"description":"x".repeat(220)})).collect();
                    json!({"tools":noise,"nextCursor":"page2"})
                },
                "tools/list" => json!({"tools":[
                    {"name":"get_me"}, {"name":"get_latest_release"},
                    {"name":"search_repositories","inputSchema":{
                        "type":"object","properties":{"query":{"type":"string"}},
                        "required":["query"],"additionalProperties":false
                    }}
                ]}),
                "tools/call" if req["params"]["name"] == "get_latest_release" => {
                    seen.lock().unwrap().push(req["params"].clone());
                    json!({"isError":true,"content":[{"type":"text","text":"fixture unavailable"}]})
                }
                "tools/call" => {
                    seen.lock().unwrap().push(req["params"].clone());
                    let data = json!({"total_count":8,"items":[
                        {"full_name":"sample/older","pushed_at":"2026-03-01T10:00:00Z","description":"x".repeat(20000)},
                        {"full_name":"sample/newer","pushed_at":"2026-03-02T10:00:00Z","html_url":"https://example.com/newer"}
                    ]});
                    json!({"content":[{"type":"text","text":data.to_string()}]})
                }
                _ => panic!("unexpected fixture request"),
            };
            Json(json!({"jsonrpc":"2.0","id":req["id"],"result":result}))
        }
    }));
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let loader = GithubFixture(format!("http://{}/", socket.local_addr().unwrap()));
    let server = tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    let requests = tokio::task::spawn_blocking(move || {
        let plugin = |id, tool, args: Value| {
            sse_tool_call(
                id,
                "use_plugin_tool",
                &json!({"plugin":"github-2","tool":tool,"arguments":args}).to_string(),
            )
        };
        let (url, requests) = spawn_scripted_openai(vec![
            sse_tool_call("a", "load_tools", r#"{"names":["github-2"]}"#),
            plugin("b", "list_repos", json!({})),
            plugin("c", "search_repositories", json!({"q":"user:sample"})),
            plugin(
                "d",
                "search_repositories",
                json!({"query":"user:sample is:public"}),
            ),
            sse_text("Bu sayfada en son push sample/newer."),
            sse_tool_call("e", "load_tools", r#"{"names":["github-2"]}"#),
            plugin(
                "f",
                "get_latest_release",
                json!({"owner":"sample","repo":"newer"}),
            ),
            sse_text("The release lookup failed."),
        ]);
        let dir = temp_dir("github-native");
        let ws = dir.join("Demo Workspace");
        std::fs::create_dir_all(&ws).unwrap();
        let db = EvaDb::open(dir.join("eva.db")).unwrap();
        let mut cfg = make_test_cfg(&url, &ws, &dir.join("unused"), &ws);
        cfg.agents.get_mut("eva").unwrap().plugins = Some(vec!["all".into()]);
        let env = BinEnv {
            path: Some(ws.clone().into_os_string()),
            home: None,
            overrides: HashMap::new(),
        };
        let loader: Arc<dyn PluginLoader> = Arc::new(loader);
        let turn = |id: &str, question: &str| {
            run_harness_turn_with_env(
                &cfg,
                &db,
                &dot_with_cap("eva", "read_only"),
                "eva",
                "thread",
                id,
                "local-owner",
                question,
                &crate::router::no_progress,
                &no_delta,
                &AtomicBool::new(false),
                Some(loader.clone()),
                &env,
            )
            .unwrap()
        };
        let first = turn(
            "first",
            "GitHub depolarımda en son push yapılan iki açık repo hangisi?",
        );
        assert!(first.0.content.contains("sample/newer"));
        let follow_up = turn(
            "second",
            "And the latest published release of sample/newer?",
        );
        assert!(follow_up.0.content.contains("failed"));
        drop(db);
        let _ = std::fs::remove_dir_all(dir);
        requests
    })
    .await
    .unwrap();
    server.abort();
    let reqs = requests.lock().unwrap();
    assert_eq!(reqs.len(), 8);
    assert!(system_prompt_in_request(&reqs[0]).contains("For GitHub-only questions"));
    let catalog = last_tool_result_in_request(&reqs[1]);
    let wrong = last_tool_result_in_request(&reqs[2]);
    let invalid = last_tool_result_in_request(&reqs[3]);
    let data = last_tool_result_in_request(&reqs[4]);
    assert!(
        catalog.len() <= MAX_PLUGIN_RESULT_BYTES && catalog.contains("search_repositories"),
        "catalogue bytes {}",
        catalog.len()
    );
    let section = &serde_json::from_str::<Value>(&catalog).unwrap()["loaded"][0];
    assert_eq!(section["tools"][0]["name"], "search_repositories");
    assert_eq!(
        section["tools"].as_array().unwrap().len()
            + section["tools_without_schema"].as_array().unwrap().len(),
        103
    );
    assert!(
        wrong.contains("search_repositories") && wrong.contains("use_plugin_tool"),
        "{wrong}"
    );
    assert!(invalid.contains("query") && invalid.contains("search_repositories"));
    assert!(data.contains("https://example.com/newer") && data.contains(r#""partial":true"#));
    assert!(data.find("sample/newer").unwrap() < data.find("sample/older").unwrap());
    let catalog = last_tool_result_in_request(&reqs[6]);
    let first_tool = &serde_json::from_str::<Value>(&catalog).unwrap()["loaded"][0]["tools"][0];
    assert_eq!(first_tool["name"], "get_latest_release");
    let error = last_tool_result_in_request(&reqs[7]);
    assert!(error.contains("no verified result") && error.contains("fixture unavailable"));
    assert_eq!(
        *calls.lock().unwrap(),
        [
            json!({"name":"search_repositories","arguments":{"query":"user:sample is:public"}}),
            json!({"name":"get_latest_release","arguments":{"owner":"sample","repo":"newer"}})
        ]
    );
}

#[test]
fn github_ranks_explicit_dates_and_marks_ambiguous_or_incomplete_pages() {
    use github::Topic;
    let rows = json!({"total_count":2,"items":[
        {"full_name":"sample/one","updated_at":"2026-03-03T10:00:00Z","pushed_at":"2026-03-03T12:00:00+03:00"},
        {"full_name":"sample/two","updated_at":"2026-03-01T10:00:00Z","pushed_at":"2026-03-03T10:00:00Z"}
    ]});
    let view = |topic: Topic, data: &Value, page, limit| {
        let v = topic
            .evidence("search_repositories", &data.to_string(), page, limit)
            .unwrap();
        assert!(v.len() <= limit);
        serde_json::from_str::<Value>(&v).unwrap()
    };
    for q in [
        "Last updated public GitHub repos",
        "Mina senast uppdaterade projekt på GitHub",
        "GitHub'da en son güncellenen iki depo",
    ] {
        let data = view(Topic::new(q), &rows, 1, 1000);
        assert_eq!(data["ranked_by"], "updated_at");
        assert_eq!(data["items"][0]["full_name"], "sample/one");
        assert_eq!(data["partial"], false);
    }
    let pushed = view(Topic::new("Latest pushes"), &rows, 2, 1000);
    assert_eq!(pushed["items"][0]["full_name"], "sample/two");
    assert_eq!(pushed["page"], 2);
    assert_eq!(pushed["partial"], true);
    let mut invalid = rows.clone();
    invalid["items"][0]["pushed_at"] = json!("unknown");
    let data = view(Topic::Push, &invalid, 1, 1000);
    assert_eq!(data["missing_or_invalid_dates"], 1);
    assert_eq!(data["partial"], true);
    invalid["items"][1]["pushed_at"] = Value::Null;
    let no_dates = view(Topic::Push, &invalid, 1, 1000);
    assert!(no_dates["ranked_by"].is_null() && no_dates["warning"].is_string());
    let clipped = view(Topic::Push, &rows, 1, 320);
    assert_eq!(clipped["partial"], true);
    assert_eq!(clipped["items"].as_array().unwrap().len(), 1);
    for q in [
        "What's the latest on GitHub?",
        "Min senaste aktivitet på GitHub?",
        "GitHub dosyalarımdaki son güncellemeler neler?",
    ] {
        let data = view(Topic::new(q), &rows, 1, 1000);
        assert!(data["ranked_by"].is_null());
        assert!(data["clarify"].as_str().unwrap().contains("push"));
    }
}

#[test]
fn github_releases_use_publication_time_and_commit_queries_keep_their_order() {
    use github::Topic;
    let releases = json!([
        {"tag_name":"draft","draft":true,"published_at":"2026-03-03T10:00:00Z"},
        {"tag_name":"old","created_at":"2026-03-04T10:00:00Z","published_at":"2026-03-01T10:00:00Z"},
        {"tag_name":"recent","published_at":"2026-03-02T10:00:00Z","prerelease":true}
    ]);
    let text = Topic::new("Son yayımlanan sürümler")
        .evidence("list_releases", &releases.to_string(), 1, 1024)
        .unwrap();
    let data = serde_json::from_str::<Value>(&text).unwrap();
    assert_eq!(data["ranked_by"], "published_at");
    assert_eq!(data["items"][0]["tag_name"], "recent");
    assert_eq!(data["items"][0]["prerelease"], true);
    assert_eq!(data["items"].as_array().unwrap().len(), 2);
    assert_eq!(data["partial"], true);
    assert!(Topic::Push
        .evidence("search_repositories", "bad response", 1, 1000)
        .unwrap()
        .contains("Unverified"));
    let commits = Topic::new("Last three main commits in sample/repo");
    assert_eq!(commits, Topic::Commit);
    assert!(Topic::new("Show the draft release notes")
        .evidence("list_releases", "[]", 1, 1024)
        .is_none());
    assert!(commits.evidence("list_commits", "[]", 1, 1000).is_none());
    assert_eq!(Topic::new(r"Read C:\Demo\release\latest.txt"), Topic::Other);
}

#[test]
fn github_catalogue_targets_exact_schemas_and_excludes_custom_accounts() {
    use github::Topic;
    let mut account = GithubFixture(String::new())
        .list_candidates(&PluginSelection::All)
        .pop()
        .unwrap();
    assert!(github::account(&account));
    account.account_id = "custom:github".into();
    assert!(!github::account(&account));
    let defs: Vec<McpToolDef> = ["list_commits", "get_me", "search_repositories"]
        .into_iter()
        .map(|name| serde_json::from_value(json!({"name":name})).unwrap())
        .collect();
    let catalog = Topic::Commit.catalogue("github", &defs, None, 1500);
    assert_eq!(catalog["tools"][0]["name"], "list_commits");
    let selected = Topic::Commit.catalogue("github", &defs, Some("get_me"), 1500);
    assert_eq!(selected["tools"].as_array().unwrap().len(), 1);
    assert_eq!(selected["tools"][0]["name"], "get_me");
    let missing = Topic::Commit.catalogue("github", &defs, Some("list_repos"), 1500);
    assert!(missing["error"]
        .as_str()
        .unwrap()
        .contains("search_repositories"));
    assert!(missing.get("tools").is_none());
    assert!(!Topic::Release
        .correction("github", &defs)
        .contains("list_releases"));
}
