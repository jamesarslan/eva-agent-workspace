//! An app whose server refuses the key before it lists any tool.
use super::*;

struct Closed(String);

impl PluginLoader for Closed {
    fn list_candidates(&self, _: &PluginSelection) -> Vec<PluginCandidate> {
        vec![PluginCandidate {
            key: "notes".into(),
            plugin_name: "Notes".into(),
            account_id: "acc-notes".into(),
            consent: PluginConsent::default(),
            eva_enabled: true,
            catalogue_line: "notes: a demo plugin.".into(),
            reader_hint: None,
            setup_guidance: vec![],
            my_chrome: false,
            with_key: true,
        }]
    }

    fn build_mcp_config(&self, id: &str) -> Result<PluginConfig, eva_plugins::Error> {
        Ok(PluginConfig {
            id: id.into(),
            summary: "Demo".into(),
            known_tool_count: None,
            transport: TransportConfig::Http { url: self.0.clone(), headers: BTreeMap::new(), secret_headers: BTreeMap::new() },
            timeouts: Timeouts::default(),
            limits: Limits::default(),
            hidden: Vec::new(),
        })
    }
}

#[test]
fn an_app_that_refuses_the_key_at_its_start_says_so_in_the_step_and_once_under_the_answer() {
    use axum::{http::StatusCode, routing::post, Router};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for (status, said, more) in [
        (StatusCode::UNAUTHORIZED, "Notes refused the key", ""),
        (StatusCode::FORBIDDEN, "Notes did not allow this", " The key may be wrong, or it may not cover this."),
    ] {
        let socket = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}/mcp", socket.local_addr().unwrap());
        runtime.spawn(async move { axum::serve(socket, Router::new().route("/mcp", post(move || async move { status }))).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let (workspace, cancel) = (eva_harness::Workspace::new(dir.path()).unwrap(), AtomicBool::new(false));
        let ctx = ToolContext::new(&workspace, &cancel);

        let notices: Arc<Mutex<Vec<MessageNotice>>> = Arc::default();
        let asks = Asks::Work { agent: "eva".into(), folder: dir.path().into(), ask: Arc::new(|_, _, _| ApprovalOutcome::Allow) };
        let plugins = WorkPlugins::with_loader(Arc::new(Closed(url.clone())), &PluginSelection::All, None, &notices, asks).unwrap();
        for _ in 0..2 {
            let step = plugins.tools()[0].run(json!({ "names": ["notes"] }), &ctx);
            assert_eq!((step.is_error, step.summary.as_str()), (true, said), "{}", step.content);
            assert!(step.content.contains("with the button \"Change the key\" under your answer in Eva, or in Plugins, under Notes."), "{}", step.content);
        }
        let shown = notices.lock().unwrap().clone();
        assert_eq!(shown.len(), 1, "one card for one app: {shown:?}");
        assert_eq!((shown[0].kind.as_str(), shown[0].text.as_str()), ("key_refused", format!("{said}.{more} Change the key in Plugins, under Notes.").as_str()));
        assert_eq!(shown[0].data, Some(json!({ "account": "acc-notes", "app": "Notes", "said": format!("{said}.{more}") })));

        // A routine shows no card, so nothing speaks of a button.
        let loader: Arc<dyn PluginLoader> = Arc::new(Closed(url));
        let candidates = loader.list_candidates(&PluginSelection::All);
        let asks = Asks::Nobody { agent: "eva".into(), folder: dir.path().into(), refused: Arc::default() };
        let session = Arc::new(PluginSession::without_chat(loader, candidates, Arc::default(), asks, Arc::default()));
        let step = LoadPluginToolsTool { session }.run(json!({ "names": ["notes"] }), &ctx);
        assert!(step.content.contains("They change the key in Plugins, under Notes.") && !step.content.contains("button"), "{}", step.content);
    }
}
