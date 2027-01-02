use super::*;
use crate::projects;
use crate::work_sessions::{self, CreateWorkSessionRequest, WorkSessionManager};
use eva_plugins::MemoryVault;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

mod api;
mod cancellation;
mod effort;
mod facts;
mod own_api;
mod places;
mod portable;

#[test]
fn managed_local_and_unknown_providers_never_use_the_openrouter_transport() {
    struct LocalOnly;
    impl Provider for LocalOnly {
        fn check(&self, _: &str) -> Result<()> { panic!("unexpected account check") }
        fn exchange(&self, _: &str, _: &str) -> Result<String> { panic!("unexpected exchange") }
        fn chat(&self, _: &str, _: Value) -> ChatResult { panic!("unexpected OpenRouter request") }
        fn compatible_chat(
            &self,
            saved: &crate::local::SharedProviderRecord,
            _: &str,
            body: Value,
            _: Option<&str>,
        ) -> ChatResult {
            assert_eq!(saved.base_url, "http://127.0.0.1:10532/v1");
            assert_eq!(body["model"], "on-device");
            Ok(frames(vec![], "stop"))
        }
    }
    let mut revision = Revision {
        generation: 0, digest: [0; 32],
        shared: Some(crate::local::SharedProviderRecord {
            provider: "eva_local".into(), base_url: "http://127.0.0.1:10532/v1".into(),
            label: "Local".into(), id: "local".into(), model: "on-device".into(),
            enabled: true, keyless: false, vault_slot: String::new(), account_id: None,
            created_at: String::new(), reasoning_effort: "auto".into(),
        }),
    };
    assert!(revision.send(&LocalOnly, A, json!({"model":"on-device"}), None).is_ok());
    revision.shared.as_mut().unwrap().base_url = "https://example.com/v1".into();
    assert!(revision.send(&LocalOnly, A, json!({}), None).is_err());
    revision.shared.as_mut().unwrap().provider = "unknown".into();
    assert!(revision.send(&LocalOnly, A, json!({}), None).is_err());
}

mod work_plugins;

const A: &str = "first-fixture-value";
const B: &str = "second-fixture-value";
const MARKER: &str = "only-the-tool-saw-this";
#[derive(Default)]
struct Fixture {
    mode: AtomicUsize,
    calls: Mutex<Vec<(String, Value)>>,
    /// The address, the key and the model of each question about a model.
    asked: Mutex<Vec<[String; 3]>>,
    /// What the service says when Eva checks a key that it took before.
    refuses: Mutex<Option<&'static str>>,
}
impl Fixture {
    fn new(mode: usize) -> Self {
        Self {
            mode: AtomicUsize::new(mode),
            ..Default::default()
        }
    }
    fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}
fn frames(deltas: Vec<Value>, finish: &str) -> ureq::Response {
    let mut raw = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n");
    for d in deltas
        .into_iter()
        .map(|d| (d, Value::Null))
        .chain([(json!({}), json!(finish))])
    {
        let v = json!({"id":"chatcmpl-demo","object":"chat.completion.chunk","created":1700000000,
            "model":"sample:free","choices":[{"index":0,"delta":d.0,"finish_reason":d.1}]});
        raw.push_str(&format!("data: {v}\n\n"));
    }
    raw.push_str("data: [DONE]\n\n");
    raw.parse().unwrap()
}
impl Provider for Fixture {
    fn know(&self, service: &str, key: &str, model: &str) {
        self.asked.lock().unwrap().push([service, key, model].map(str::to_string));
    }
    fn check(&self, key: &str) -> Result<()> {
        if let Some(reason) = *self.refuses.lock().unwrap() {
            return Err(reason);
        }
        match key {
            A | B => Ok(()),
            "mock-unavailable" => Err(PROVIDER),
            _ => Err(AUTH),
        }
    }
    fn exchange(&self, code: &str, verifier: &str) -> Result<String> {
        assert_eq!(verifier.len(), 43);
        if code == "approved" {
            Ok(A.into())
        } else {
            Err(AUTH)
        }
    }
    fn chat(&self, key: &str, body: Value) -> ChatResult {
        let mut calls = self.calls.lock().unwrap();
        let mode = self.mode.load(Ordering::Acquire);
        calls.push((key.into(), body));
        if mode == 1 {
            return Err(LIMITED.into());
        }
        if mode == 2 {
            return Err(AUTH.into());
        }
        if mode == 3 {
            return Ok(frames(vec![], "stop"));
        }
        if mode == 4 {
            return Err(PROVIDER.into());
        }
        if mode == 8 {
            return accept_chat(Err(upstream_failure(402, "")), ChatEndpoint::OpenRouter, false);
        }
        if mode == 9 {
            return accept_chat(Err(upstream_failure(429, "Retry-After: 61\r\n")), ChatEndpoint::OpenRouter, false);
        }
        if mode == 14 {
            let frame = json!({"choices":[{"index":0,"delta":{"content":"Here."},"finish_reason":"stop"}]});
            return Ok(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n: {MARKER}\n\ndata: {frame}\n\ndata: [DONE]\n\n"
            )
            .parse()
            .unwrap());
        }
        if mode == 10 {
            let frame = json!({"error":{"code":429,"message":MARKER}});
            return Ok(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {frame}\n\n"
            )
            .parse()
            .unwrap());
        }
        if let (12 | 13, 1) = (mode, calls.len()) {
            let why = if mode == 12 { "unknown field `stream_options`" } else { "maximum context length is 8192 tokens" };
            let raw = format!("HTTP/1.1 400 Bad Request\r\n\r\n{MARKER}: {why}");
            return accept_chat(Err(ureq::Error::Status(400, raw.parse().unwrap())), ChatEndpoint::Compatible, false);
        }
        if mode == 11 {
            let last = &calls.last().unwrap().1["messages"].as_array().unwrap().last().unwrap()["role"];
            if last == "user" {
                return Ok(frames(vec![
                    json!({"role":"assistant","tool_calls":[{"index":0,"id":format!("call_{}",calls.len()),
                        "type":"function","function":{"name":work_plugins::NAME,"arguments":""}}]}),
                    json!({"tool_calls":[{"index":0,"function":{"arguments":json!({"namespace":"default"}).to_string()}}]}),
                ], "tool_calls"));
            }
        }
        if matches!(mode, 429 | 502..=504) && calls.len() == 1 {
            return accept_chat(Err(upstream_failure(mode as u16, "")), ChatEndpoint::OpenRouter, false);
        }
        if calls.len() == 1 && matches!(mode, 5..=7) {
            let (name, args) = if mode == 5 {
                ("read", json!({"path":"example.txt"}))
            } else if mode == 7 {
                ("write", json!({"path":"result.txt","content":"fixture\n"}))
            } else {
                ("bash", json!({"command":"cat example.txt"}))
            };
            return Ok(frames(
                vec![
                    json!({"role":"assistant","tool_calls":[{"index":0,"id":"call_demo","type":"function","function":{"name":name,"arguments":""}}]}),
                    json!({"tool_calls":[{"index":0,"function":{"arguments":args.to_string()}}]}),
                ],
                "tool_calls",
            ));
        }
        Ok(frames(
            vec![
                json!({"role":"assistant","content":"Sample "}),
                json!({"content":"answer"}),
            ],
            "stop",
        ))
    }
}

/// What can be wrong with an account whose key was saved while everything worked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Trouble {
    None,
    Refused,
    PlanUsedUp,
    Away,
    /// The key is gone from the vault.
    KeyGone,
    /// The service takes the key and refuses the question.
    RefusedInTheChat,
}

/// The accounts of a made-up service with one saved account that is in this trouble, and its ID.
pub(crate) fn with_trouble(cfg: Arc<EvaConfig>, db: EvaDb, trouble: Trouble) -> (Arc<Accounts>, String) {
    let fixture = Arc::new(Fixture::new(if trouble == Trouble::RefusedInTheChat { 2 } else { 0 }));
    let mut accounts = Accounts::new(cfg, db);
    accounts.provider = fixture.clone();
    accounts.vault = Arc::new(MemoryVault::default());
    let id = accounts.save(Target::New("Demo account".into()), A).unwrap();
    *fixture.refuses.lock().unwrap() = match trouble {
        Trouble::Refused => Some(AUTH),
        Trouble::PlanUsedUp => Some(PAYMENT),
        Trouble::Away => Some(PROVIDER),
        _ => None,
    };
    if trouble == Trouble::KeyGone {
        accounts.vault.delete(VAULT_SERVICE, &slot(&id)).unwrap();
    }
    (Arc::new(accounts), id)
}

struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("eva model's {}", Uuid::new_v4().simple()));
        std::fs::create_dir(&dir).unwrap();
        Self(projects::canonicalize_clean(dir).unwrap())
    }
    fn accounts(&self, mode: usize) -> (Arc<Accounts>, Arc<Fixture>) {
        let db = EvaDb::open(self.0.join("data/eva.db")).unwrap();
        let mut a = Accounts::new(Arc::new(EvaConfig::default()), db);
        let fixture = Arc::new(Fixture::new(mode));
        a.provider = fixture.clone();
        a.vault = Arc::new(MemoryVault::default());
        (Arc::new(a), fixture)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn native_availability_uses_configured_routes_without_probing_them() {
    let scratch = Scratch::new();
    let (mut accounts, fixture) = scratch.accounts(0);
    for (lanes, chat, work) in [
        ("", false, false),
        ("kind='openai'\nenabled=false", false, false),
        ("kind='openai'\napi_key_env='MISSING_FIXTURE_KEY'", false, false),
        ("kind='openai'\npurposes=['fast_tool']", false, false),
        ("kind='openai'\nmodel='test'\nbase_url='http://127.0.0.1:1/v1'", true, true),
        ("kind='cli'\nbin='fixture-only'", true, true),
    ] {
        let mut cfg = if lanes.is_empty() {
            EvaConfig::default()
        } else {
            toml::from_str(&format!("[[lanes]]\nid='example'\n{lanes}")).unwrap()
        };
        cfg.resolve_lane_keys_with(|_| None, &MemoryVault::default());
        Arc::get_mut(&mut accounts).unwrap().cfg = Arc::new(cfg);
        let view = accounts.report().unwrap();
        assert_eq!(view["native_default_configured"], chat, "{lanes}");
        assert_eq!(view["native_work_configured"], work, "{lanes}");
        assert!(!view.to_string().contains("127.0.0.1:1"));
    }
    Arc::get_mut(&mut accounts).unwrap().cfg = Arc::new(EvaConfig::default());
    for (label, selected) in [("First", false), ("Second", true)] {
        let rec = crate::local::SharedProviderRecord {
            account_id: None,
            id: Uuid::new_v4().simple().to_string(), label: label.to_string(),
            provider: "openai_compat".to_string(), model: "fixture".to_string(),
            base_url: "http://127.0.0.1:1/v1".to_string(), vault_slot: String::new(),
            reasoning_effort: String::new(), created_at: String::new(), keyless: true, enabled: true,
        };
        crate::local::save_shared_provider(&accounts.db, "owner", &rec, "", selected, false).unwrap();
        let view = accounts.report().unwrap();
        assert_eq!(view["native_work_configured"], selected);
        assert_eq!(view["native_default_configured"], false);
    }
    assert_eq!(fixture.calls(), 0);
}

#[test]
fn native_availability_does_not_count_an_unapproved_backup() {
    let scratch = Scratch::new();
    let (mut accounts, fixture) = scratch.accounts(0);
    let mut cfg: EvaConfig = toml::from_str(r#"
        [[lanes]]
        id = "desk"
        kind = "openai"
        base_url = "http://127.0.0.1:8080/v1"
        model = "demo-local"
        api_key_env = "MISSING_FIXTURE_KEY"
        [[lanes]]
        id = "hosted"
        kind = "vertex"
        model = "gemini-4-carbon"
        project_id = "demo-project"
    "#).unwrap();
    cfg.resolve_lane_keys_with(|_| None, &MemoryVault::default());
    Arc::get_mut(&mut accounts).unwrap().cfg = Arc::new(cfg);
    let report = || accounts.report().unwrap();
    let view = report();
    assert_eq!(view["native_first"], "desk");
    assert_eq!(view["native_default_configured"], false);
    assert_eq!(view["native_work_configured"], false);
    accounts.cfg.lane_choice.set(Some(crate::config::LaneChoice { takes_over: Some(true), ..Default::default() }));
    let view = report();
    assert_eq!(view["native_first"], "hosted");
    assert_eq!(view["native_default_configured"], true);
    use eva_helpers::presets::{update, Change, Preset};
    let data = accounts.db.data_dir();
    let preset = Preset {
        name: "daily".into(), primary: "hosted".into(), worker: Some("desk".into()), routes: Default::default(),
    };
    update(&data, Change::Add { preset }, |_| Ok(())).unwrap();
    update(&data, Change::Use { name: "daily".into() }, |_| Ok(())).unwrap();
    let view = report();
    assert_eq!(view["native_default_configured"], false, "tool sessions need the preset's worker too");
    assert_eq!(view["native_work_configured"], true, "text-only Work needs only the primary");
    assert_eq!(fixture.calls(), 0);
}

#[test]
fn the_first_native_model_follows_the_order_while_new_chats_start_with_an_account() {
    let scratch = Scratch::new();
    let (mut accounts, _) = scratch.accounts(0);
    let lane = |id: &str| format!("[[lanes]]\nid='{id}'\nkind='openai'\nmodel='demo-{id}'\nbase_url='http://127.0.0.1:1/v1'\n");
    let mut cfg: EvaConfig = toml::from_str(&(lane("alpha") + &lane("beta"))).unwrap();
    cfg.resolve_lane_keys_with(|_| None, &MemoryVault::default());
    Arc::get_mut(&mut accounts).unwrap().cfg = Arc::new(cfg);
    let answers = |order: &[&str]| {
        let order = order.iter().map(|id| id.to_string()).collect();
        accounts.cfg.lane_choice.set(Some(crate::config::LaneChoice { order, ..Default::default() }));
        let view = accounts.report().unwrap();
        assert_eq!(view["native_first"], json!(accounts.cfg.answering_lanes()[0].id));
        (view["native_first"].clone(), view["active_summary"]["chat"]["account_id"].clone())
    };
    assert_eq!(answers(&["beta"]).0, "beta");
    let rec = crate::local::SharedProviderRecord {
        account_id: None, id: Uuid::new_v4().simple().to_string(), label: "Demo account".into(),
        provider: "openai_compat".into(), model: "demo-large".into(), base_url: "http://127.0.0.1:1/v1".into(),
        vault_slot: String::new(), reasoning_effort: String::new(), created_at: String::new(), keyless: true, enabled: true,
    };
    crate::local::save_shared_provider(&accounts.db, "owner", &rec, "", true, false).unwrap();
    assert_eq!(answers(&["beta"]), (json!("beta"), json!(rec.connection_id())));
    assert_eq!(answers(&["alpha"]).0, "alpha");
}

#[test]
fn model_connections_mark_only_loopback_and_eva_local_accounts_as_local() {
    let scratch = Scratch::new();
    let (accounts, _) = scratch.accounts(0);
    let make = |id: &str, provider: &str, base_url: &str, keyless: bool, vault_slot: &str| {
        crate::local::SharedProviderRecord {
            account_id: None,
            id: id.into(),
            label: format!("Demo {id}"),
            provider: provider.into(),
            model: "demo-model".into(),
            base_url: base_url.into(),
            vault_slot: vault_slot.into(),
            reasoning_effort: String::new(),
            created_at: String::new(),
            keyless,
            enabled: true,
        }
    };
    for (rec, key) in [
        (make("loopback", "openai_compat", "http://127.0.0.1:11434/v1", true, ""), ""),
        (make("lan", "openai_compat", "https://192.0.2.10:8080/v1", false, "lane:lan"), A),
        (make("hosted", "openrouter", ENDPOINT, false, "lane:hosted"), A),
    ] {
        crate::local::save_shared_provider(&accounts.db, "owner", &rec, key, false, false).unwrap();
    }
    let mut rows = crate::local::list_shared_providers(&accounts.db);
    rows.push(make("own", "eva_local", "http://127.0.0.1:10532/v1", false, ""));
    accounts
        .db
        .open_conn()
        .unwrap()
        .execute(
            "UPDATE settings SET value=?1 WHERE key='model_router.providers'",
            [serde_json::to_string(&rows).unwrap()],
        )
        .unwrap();

    let view = accounts.report().unwrap();
    let local_of = |id: &str| {
        view["model_connections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == format!("shared:{id}"))
            .unwrap()["local"]
            .clone()
    };
    assert_eq!(local_of("loopback"), json!(true));
    assert_eq!(local_of("own"), json!(true));
    assert_eq!(local_of("lan"), json!(false));
    assert_eq!(local_of("hosted"), json!(false));
}

#[test]
fn connection_lifecycle_stores_only_metadata_never_changes_default_and_refuses_stale_writes() {
    let scratch = Scratch::new();
    let (mut a, _) = scratch.accounts(0);
    assert_eq!(account_name("Desk-Work").unwrap(), "Desk-Work");
    assert!(account_name("Demo sk-or-placeholder").is_err());
    let response = a
        .change(
            "owner",
            Action::Add,
            &serde_json::to_vec(&json!({"label":"Home","api_key":A})).unwrap(),
        )
        .unwrap();
    let id = response["id"].as_str().unwrap();
    assert!(managed_id(id));
    let vault = a.vault.clone();
    Arc::get_mut(&mut a).unwrap().vault = Arc::new(eva_plugins::UnavailableVault);
    let entry = &a.report().unwrap()["model_connections"][0];
    assert_eq!(entry["label"], "Home");
    assert_eq!(entry["ready"], true);
    assert_eq!(a.check(id, None).err(), Some(VAULT));
    assert_eq!(a.report().unwrap()["model_connections"][0]["ready"], false);
    Arc::get_mut(&mut a).unwrap().vault = vault;
    a.check(id, None).unwrap();
    assert_eq!(a.report().unwrap()["model_connections"][0]["ready"], true);
    assert!(a.target("home", "").is_err());
    let outdated = a.target("", id).unwrap();
    assert_eq!(
        a.save(a.target("", id).unwrap(), "expired-demo")
            .unwrap_err(),
        AUTH
    );
    assert_eq!(a.secret(id).unwrap(), A);
    assert_eq!(a.save(a.target("", id).unwrap(), B).unwrap(), id);
    assert_eq!(a.save(outdated, A).unwrap_err(), BUSY);
    assert_eq!(a.secret(id).unwrap(), B);
    assert!(a.target("should not write", id).is_err());
    let report = a.report().unwrap().to_string();
    assert!(
        !report.contains(A)
            && !report.contains(B)
            && !report.contains("api_key")
            && !report.contains(ENDPOINT)
    );
    assert!(!a.db.data_dir().join("eva.toml").exists());
    let audit: String =
        a.db.open_conn()
            .unwrap()
            .query_row("SELECT group_concat(detail) FROM audit_log", [], |r| {
                r.get(0)
            })
            .unwrap();
    assert!(!audit.contains(A) && !audit.contains("Home"));
    let pending = a.target("", id).unwrap();
    a.remove(id).unwrap();
    assert_eq!(a.secret(id).unwrap_err(), MISSING);
    assert!(a.save(pending, A).is_err());
    assert_eq!(a.report().unwrap()["model_connections"], json!([]));
    let reused = a.save(a.target("Home", "").unwrap(), B).unwrap();
    assert_ne!(id, reused);
    assert!(a.secret(id).is_err());
}

#[test]
fn openrouter_code_is_single_use_owner_bound_cancellable_and_expires() {
    assert_eq!(
        openrouter::challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
    let scratch = Scratch::new();
    let (a, _) = scratch.accounts(0);
    let begin = || {
        a.change("owner", Action::Authorize, br#"{"label":"Demo"}"#)
            .unwrap()
    };
    let start = begin();
    let id = start["request_id"].as_str().unwrap();
    let url = start["url"].as_str().unwrap();
    assert!(url.starts_with("https://openrouter.ai/auth?code_challenge="));
    assert!(url.ends_with("&code_challenge_method=S256&key_label=Eva"));
    assert!(!url.contains("callback") && !url.contains(id));
    assert!(!start
        .to_string()
        .contains(&a.pending.lock().unwrap()[id].verifier));
    assert!(a.take("another", id).is_err());
    a.take("owner", id).unwrap();
    assert!(a.take("owner", id).is_err());
    let expired = begin();
    let id = expired["request_id"].as_str().unwrap();
    a.pending.lock().unwrap().get_mut(id).unwrap().at = Instant::now() - EXPIRES;
    assert!(a.take("owner", id).is_err());
    let active = begin();
    let input =
        serde_json::to_vec(&json!({"request_id":active["request_id"],"code":"approved"})).unwrap();
    assert!(a.change("owner", Action::Complete, &input).is_ok());
    assert_eq!(
        a.change("owner", Action::Complete, &input).unwrap_err(),
        LOGIN
    );
    assert_eq!(
        a.report().unwrap()["model_connections"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn provider_selection_never_changes_sandbox_trust_or_existing_preset() {
    use HarnessKind::*;
    let ok = |h, p, a, s, t, l| compatible(h, p, a, s, t, l).is_ok();
    let safe = WorkLevel::Safe;
    let strict = TrustMode::Strict;
    assert!(ok(Omp, "default", false, false, strict, safe));
    for agent in [Claude, Codex, Eva, Freehand] {
        assert!(!ok(agent, "", false, false, strict, safe))
    }
    assert!(!ok(Omp, "other", false, false, strict, safe));
    assert!(!ok(Omp, "", true, false, strict, safe));
    assert!(!ok(Omp, "", false, true, strict, safe));
    assert!(!ok(
        Omp,
        "",
        false,
        false,
        TrustMode::ExperiencedEngineer,
        safe
    ));
    assert_eq!(
        ok(
            Freehand,
            "",
            false,
            false,
            TrustMode::ExperiencedEngineer,
            WorkLevel::Turbo
        ),
        cfg!(unix)
    );
}

fn message() -> Value {
    json!({"model":MODEL,"stream":true,"messages":[{"role":"user","content":"Demo"}]})
}
async fn post_model(path: &str, body: Value) -> (u16, String) {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || {
        let output = ureq::post(&path)
            .timeout(Duration::from_secs(60))
            .send_json(body);
        let response = match output {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(e) => panic!("{e}"),
        };
        (response.status(), response.into_string().unwrap())
    })
    .await
    .unwrap()
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_accounts_stream_independently_and_reconnect_never_redirects_a_running_session()
{
    let scratch = Scratch::new();
    let (a, fixture) = scratch.accounts(0);
    let id1 = a.save(a.target("One", "").unwrap(), A).unwrap();
    let id2 = a.save(a.target("Two", "").unwrap(), B).unwrap();
    let b1 = Bridge::start(a.clone(), &id1, "ws_1000000000", HarnessKind::Omp)
        .await
        .unwrap();
    let b2 = Bridge::start(a.clone(), &id2, "ws_2000000000", HarnessKind::Omp)
        .await
        .unwrap();
    let url1 = format!("{}/chat/completions", b1.base);
    let url2 = format!("{}/chat/completions", b2.base);
    assert_ne!(url1, url2);
    assert_eq!(post_model(&url1, message()).await.0, 400);
    assert_eq!(fixture.calls(), 0);
    b1.enable().unwrap();
    b2.enable().unwrap();
    let body = |text: &str| json!({"model":MODEL,"stream":true,"messages":[{"role":"user","content":text}],"store":true});
    let (r1, r2) = tokio::join!(
        post_model(&url1, body("one")),
        post_model(&url2, body("two"))
    );
    for (status, text) in [r1, r2] {
        assert_eq!(status, 200);
        assert!(text.contains("Sample ") && text.contains("answer") && text.contains("[DONE]"));
        assert!(!text.contains(A) && !text.contains(B));
    }
    {
        let calls = fixture.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        for (k, v) in calls.iter() {
            assert_eq!(
                v["messages"][0]["content"],
                if k == A { "one" } else { "two" }
            );
            assert_eq!(v["model"], MODEL);
            assert_eq!(
                v["provider"]["max_price"],
                json!({"request":0,"prompt":0,"completion":0})
            );
            assert!(v.get("store").is_none());
        }
    }
    a.save(a.target("", &id1).unwrap(), B).unwrap();
    assert_eq!(b1.check().await.unwrap_err(), BUSY);
    assert_eq!(post_model(&url1, message()).await.0, 400);
    a.remove(&id2).unwrap();
    assert!(b2.check().await.is_err());
    assert_eq!(post_model(&url2, message()).await.0, 400);
    assert_eq!(fixture.calls(), 2);
}

fn upstream_failure(code: u16, headers: &str) -> ureq::Error {
    let raw = format!("HTTP/1.1 {code} {MARKER}\r\n{headers}\r\n{MARKER}");
    ureq::Error::Status(code, raw.parse().unwrap())
}

#[tokio::test]
async fn provider_recovery_distinguishes_payment_rate_access_timeout_and_outage_without_echoes() {
    for (upstream, status, code, message) in [
        (401, 422, "reconnect_required", AUTH),
        (403, 422, "provider_forbidden", ACCESS),
        (402, 402, "payment_required", PAYMENT),
        (429, 429, "model_limited", LIMITED),
        (408, 504, "provider_timeout", TIMEOUT),
        (504, 504, "provider_timeout", TIMEOUT),
        (503, 502, "provider_unavailable", PROVIDER),
    ] {
        let header = format!("Retry-After: {MARKER}\r\n");
        let reason = accept(Err(upstream_failure(upstream, &header))).unwrap_err();
        assert_eq!(reason, message);
        let reply = response(Err(reason));
        assert_eq!(reply.status().as_u16(), status);
        assert_eq!(reply.headers()["cache-control"], "no-store");
        let body = axum::body::to_bytes(reply.into_body(), 512).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"error":message, "code":code})
        );
    }
    for (kind, expected) in [
        (std::io::ErrorKind::TimedOut, TIMEOUT),
        (std::io::ErrorKind::ConnectionRefused, PROVIDER),
    ] {
        let error = std::io::Error::new(kind, MARKER);
        assert_eq!(accept(Err(error.into())).unwrap_err(), expected);
    }
}

#[tokio::test]
async fn rate_hints_round_up_valid_delays_and_discard_ambiguous_values() {
    for (seconds, hint) in RETRY_HINTS {
        assert_eq!(retry_hint(&seconds.to_string(), 0), Some(*hint));
    }
    assert_eq!(
        retry_hint("Thu, 01 Jan 1970 00:01:01 GMT", 0),
        Some(rate_limit!("2 minutes"))
    );
    for ignored in [
        "",
        "-1",
        "0",
        "86401",
        "30 s",
        "1.5",
        "Thu, 01 Jan 1970 00:00:00 GMT",
        MARKER,
    ] {
        assert_eq!(retry_hint(ignored, 0), None);
    }
    for header in ["", "Retry-After: 10\r\nRetry-After: 60\r\n"] {
        assert_eq!(
            accept(Err(upstream_failure(429, header))).unwrap_err(),
            LIMITED
        );
    }
    let failure = upstream_failure(429, "Retry-After: 61\r\n");
    let reply = response(Err(accept(Err(failure)).unwrap_err()));
    assert_eq!(reply.status(), StatusCode::TOO_MANY_REQUESTS);
    let body = axum::body::to_bytes(reply.into_body(), 512).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({"error":rate_limit!("2 minutes"), "code":"model_limited", "retry_after_seconds":120})
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn desktop_native_chat_can_retry_pre_stream_errors_on_the_same_account() {
    let scratch = Scratch::new();
    for status in [429, 502, 503, 504] {
        let (a, fixture) = scratch.accounts(status);
        let id = a.save(a.target(&format!("Demo{status}"), "").unwrap(), A).unwrap();
        let b = Bridge::chat(a, &id, crate::config::ChatEngine::Harness).await.unwrap();
        b.pin_native_chat().unwrap();
        let url = format!("{}/chat/completions", b.base);
        let first = post_model(&url, message()).await;
        assert_eq!(first.0, status as u16);
        assert!(!first.1.contains(MARKER));
        assert!(b.reason().is_some());
        assert_eq!(post_model(&url, message()).await.0, 200);
        assert_eq!(b.reason(), None);
        let calls = fixture.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, A);
        assert_eq!(calls[0], calls[1]);
    }
}

/// Eva Native reads why a request was refused and sends one that fits. Without the reason a saved
/// connection stops at the first refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_chat_learns_why_a_saved_connection_refused_and_can_go_on() {
    use eva_harness::Model as _;
    let scratch = Scratch::new();
    for mode in [12, 13] {
        let (a, fixture) = scratch.accounts(mode);
        let id = a.save(a.target(&format!("Demo{mode}"), "").unwrap(), A).unwrap();
        let b = Bridge::chat(a, &id, crate::config::ChatEngine::Harness).await.unwrap();
        b.pin_native_chat().unwrap();
        let client = eva_harness::OpenAiClient::new(eva_harness::OpenAiConfig::new(&b.base, MODEL));
        let ask = move || client.complete(&[eva_harness::Message::user("Demo")], &[], &mut |_| {});
        let (first, second) = tokio::task::spawn_blocking(move || (ask(), ask())).await.unwrap();
        if mode == 12 {
            assert_eq!(first.unwrap().content, "Sample answer");
        } else {
            let err = first.unwrap_err();
            assert!(eva_harness::context::too_long_reason(&err).is_some(), "{err}");
            assert!(!err.to_string().contains(MARKER));
        }
        assert_eq!(second.unwrap().content, "Sample answer");
        let sent = fixture.calls.lock().unwrap();
        assert_eq!(sent[1].1.get("stream_options").is_none(), mode == 12);
        assert_eq!(b.reason(), None);
    }
}

#[test]
fn only_eva_native_can_ask_a_saved_connection_for_less_thinking() {
    let revision = |effort: &str| Revision {
        generation: 0, digest: [0; 32],
        shared: Some(crate::local::SharedProviderRecord {
            provider: "openai_compat".into(), base_url: "http://127.0.0.1:10532/v1".into(),
            label: "Local".into(), id: "local".into(), model: "on-device".into(),
            enabled: true, keyless: true, vault_slot: String::new(), account_id: None,
            created_at: String::new(), reasoning_effort: effort.into(),
        }),
    };
    let ask = |extra: Value, native: bool| {
        let mut body = message();
        body["model"] = json!("on-device");
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        relay::pinned(body, &revision("high"), native).unwrap()
    };
    for less in [
        json!({"chat_template_kwargs":{"enable_thinking":false}}),
        json!({"chat_template_kwargs":{"enable_thinking":false},"reasoning_effort":"low"}),
        json!({"thinking":{"type":"disabled"}}),
        json!({"reasoning":{"effort":"low"}}),
        json!({"reasoning_effort":"none"}),
    ] {
        let (name, value) = less.as_object().unwrap().iter().next().unwrap();
        let sent = ask(less.clone(), true);
        assert_eq!(sent.get(name), Some(value));
        // The request already holds the right level for a person's own server, or none.
        assert_eq!(sent.get("reasoning_effort"), less.get("reasoning_effort"), "{sent}");
        let sent = ask(less.clone(), false);
        assert_eq!(sent["reasoning_effort"], "high");
        assert!(name == "reasoning_effort" || sent.get(name).is_none(), "{sent}");
    }
    let sent = ask(json!({"chat_template_kwargs":{"enable_thinking":false},"reasoning_effort":"unknown"}), true);
    assert!(sent.get("reasoning_effort").is_none(), "{sent}");
    // Eva Native does not know that this relay leads to OpenRouter, which has another field for it.
    let managed = Revision { generation: 0, digest: [0; 32], shared: None };
    let mut body = message();
    body["chat_template_kwargs"] = json!({"enable_thinking":false});
    let sent = relay::pinned(body, &managed, true).unwrap();
    assert!(sent.get("chat_template_kwargs").is_none(), "{sent}");
    // The same for the fields that make llama.cpp say how far it is.
    for name in ["return_progress", "timings_per_token"] {
        for (value, native, passes) in [(json!(true), true, true), (json!("path"), true, false), (json!(true), false, false)] {
            assert_eq!(ask(json!({name: value}), native).get(name).is_some(), passes);
        }
    }
    let mut body = message();
    body["return_progress"] = json!(true);
    body["timings_per_token"] = json!(true);
    let sent = relay::pinned(body, &managed, true).unwrap();
    assert!(sent.get("return_progress").is_none() && sent.get("timings_per_token").is_none());
    let other = ask(json!({"chat_template_kwargs":{"custom":"value"},"reasoning":{"effort":"high"}}), true);
    assert!(other.get("chat_template_kwargs").is_none() && other.get("reasoning").is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reconnecting_during_native_retry_never_sends_to_the_new_account() {
    let scratch = Scratch::new();
    let (a, fixture) = scratch.accounts(503);
    let id = a.save(a.target("Original", "").unwrap(), A).unwrap();
    let b = Bridge::chat(a.clone(), &id, crate::config::ChatEngine::Harness).await.unwrap();
    b.pin_native_chat().unwrap();
    let url = format!("{}/chat/completions", b.base);
    assert_eq!(post_model(&url, message()).await.0, 503);
    a.save(a.target("", &id).unwrap(), B).unwrap();
    assert_eq!(post_model(&url, message()).await.0, 400);
    assert_eq!(b.reason(), Some(BUSY));
    assert_eq!(fixture.calls(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_connection_to_a_local_server_gets_the_window_that_server_has_loaded() {
    let scratch = Scratch::new();
    let (accounts, _) = scratch.accounts(0);
    let auto = eva_turns::LaneModelOptions::default();
    let store = eva_turns::ContextWindowStore::for_turns(scratch.0.join("state"));
    for (keyless, expected) in [
        (true, (crate::fake_model::LOADED, eva_turns::WindowSource::Server)),
        (false, (32_768, eva_turns::WindowSource::Assumed)),
    ] {
        let id = Uuid::new_v4().simple().to_string();
        let (vault_slot, key) = if keyless { (String::new(), "") } else { (format!("lane:{id}"), A) };
        let rec = crate::local::SharedProviderRecord {
            account_id: None, id, label: format!("Local {keyless}"),
            provider: "openai_compat".into(), model: "demo-model".into(), base_url: crate::fake_model::start(0),
            vault_slot, reasoning_effort: String::new(), created_at: String::new(), keyless, enabled: true,
        };
        crate::local::save_shared_provider(&accounts.db, "owner", &rec, key, false, false).unwrap();
        let id = format!("shared:{}", rec.id);
        let bridge = Bridge::chat(accounts.clone(), &id, crate::config::ChatEngine::Harness).await.unwrap();
        let lane = crate::local::bridge_lane(&bridge);
        let context = auto.context_for(&lane, "demo-model", &Default::default(), &store);
        assert_eq!((context.window.tokens, context.window.source), expected, "keyless: {keyless}");
    }
}

#[test]
fn chat_limits_retries_to_transient_statuses_without_a_server_wait() {
    for endpoint in [ChatEndpoint::Compatible, ChatEndpoint::OpenRouter] {
        for code in [400, 401, 402, 403, 404, 408, 429, 500, 502, 503, 504] {
            for headers in ["", "Retry-After: 80\r\n", "Retry-After: bad\r\n"] {
                let e = accept_chat(Err(upstream_failure(code, headers)), endpoint, false).unwrap_err();
                let retry = matches!(code, 429 | 502..=504) && headers.is_empty();
                assert_eq!(e.retry.map(|s| s.as_u16()), retry.then_some(code));
                assert!(!e.message.contains(MARKER));
                // The mark of the account shows it, unless the message itself was wrong.
                assert_eq!(cannot_answer(e.message), !matches!(code, 400 | 404) || matches!(endpoint, ChatEndpoint::OpenRouter), "{code}: {}", e.message);
                if matches!(endpoint, ChatEndpoint::Compatible) {
                    assert!(!e.message.contains("OpenRouter"));
                }
            }
        }
    }
}

#[test]
fn a_model_server_that_is_not_there_gets_one_plain_sentence() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let reply = ureq::post(&format!("http://127.0.0.1:{port}/v1/chat/completions")).send_string("{}");
    let failed = accept_chat(reply, ChatEndpoint::Compatible, false).unwrap_err();
    assert_eq!(failed.message, "The model server does not answer. Start it, or check its address in Models.");
    assert!(cannot_answer(failed.message));
    // One that takes the request and hangs up does not answer, either.
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1/chat/completions", server.local_addr().unwrap());
    let hangs_up = std::thread::spawn(move || drop(server.accept().unwrap()));
    let failed = accept_chat(ureq::post(&url).send_string("{}"), ChatEndpoint::Compatible, false).unwrap_err();
    hangs_up.join().unwrap();
    assert!(cannot_answer(failed.message), "{}", failed.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_chat_latches_denials_waits_and_errors_inside_a_stream() {
    let scratch = Scratch::new();
    for (mode, reason) in [(2, AUTH), (8, PAYMENT), (9, rate_limit!("2 minutes")), (10, LIMITED)] {
        let (a, fixture) = scratch.accounts(mode);
        let id = a.save(a.target(&format!("Demo{mode}"), "").unwrap(), A).unwrap();
        let b = Bridge::chat(a, &id, crate::config::ChatEngine::Harness).await.unwrap();
        b.pin_native_chat().unwrap();
        let url = format!("{}/chat/completions", b.base);
        let (_, text) = post_model(&url, message()).await;
        assert!(text.contains(reason) && !text.contains(MARKER));
        assert_eq!(post_model(&url, message()).await.0, 400);
        assert_eq!(b.reason(), Some(reason));
        assert_eq!(fixture.calls(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_of_life_reaches_the_harness_without_the_providers_words() {
    let scratch = Scratch::new();
    let (a, _) = scratch.accounts(14);
    let id = a.save(a.target("Demo", "").unwrap(), A).unwrap();
    let b = Bridge::chat(a, &id, crate::config::ChatEngine::Harness).await.unwrap();
    b.pin_native_chat().unwrap();
    let (status, text) = post_model(&format!("{}/chat/completions", b.base), message()).await;
    assert_eq!(status, 200);
    assert!(text.starts_with(":\n\ndata: ") && text.contains("Here.") && !text.contains(MARKER), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_errors_latch_through_agent_retries_and_never_switch_routes() {
    let scratch = Scratch::new();
    for (i, reason) in [
        (1, LIMITED),
        (2, AUTH),
        (3, relay::RESPONSE),
        (4, PROVIDER),
        (8, PAYMENT),
        (9, rate_limit!("2 minutes")),
        (10, LIMITED),
        (429, LIMITED),
        (503, PROVIDER),
    ] {
        let (a, fixture) = scratch.accounts(i);
        let id = a
            .save(a.target(&format!("Demo{i}"), "").unwrap(), A)
            .unwrap();
        let b = Bridge::start(a, &id, "ws_1111111111", HarnessKind::Omp)
            .await
            .unwrap();
        b.enable().unwrap();
        let url = format!("{}/chat/completions", b.base);
        let first = post_model(&url, message()).await;
        assert!(first.1.contains(reason));
        assert!(!first.1.contains(MARKER));
        assert_eq!(post_model(&url, message()).await.0, 400);
        assert_eq!(b.reason(), Some(reason));
        assert!(b.enable().is_err());
        assert_eq!(fixture.calls(), 1);
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_pinned_routes_and_hosted_tools_cannot_ride_the_selected_model() {
    let scratch = Scratch::new();
    let (a, fixture) = scratch.accounts(0);
    let id = a.save(a.target("Demo", "").unwrap(), A).unwrap();
    for (field, v) in [
        ("model", json!("different")),
        ("models", json!(["alternative"])),
        ("provider", json!({})),
        ("plugins", json!([])),
        ("tools", json!([{"type":"web_search"}])),
        ("stream", json!(false)),
    ] {
        let b = Bridge::start(a.clone(), &id, "ws_3333333333", HarnessKind::Omp)
            .await
            .unwrap();
        b.enable().unwrap();
        let mut body = message();
        body[field] = v;
        assert_eq!(
            post_model(&format!("{}/chat/completions", b.base), body)
                .await
                .0,
            400
        );
    }
    assert_eq!(fixture.calls(), 0);
}

#[tokio::test]
async fn stale_or_incompatible_accounts_never_create_a_work_session_or_overwrite_a_project() {
    let scratch = Scratch::new();
    let (a, fixture) = scratch.accounts(0);
    let db = a.db.clone();
    let folder = scratch.0.join("example-project");
    std::fs::create_dir_all(&folder).unwrap();
    let projects::AddOutcome::Added(p) = projects::add_project(&db, &folder, Some("demo")).unwrap()
    else {
        panic!()
    };
    let id = a.save(a.target("One", "").unwrap(), A).unwrap();
    let mut manager = WorkSessionManager::new(a.cfg.clone(), db.clone());
    manager.accounts = a;
    let mgr = Arc::new(manager);
    for (h, preset, choice) in [
        ("claude", "", id.as_str()),
        ("omp", "personal", id.as_str()),
        ("omp", "", "missing"),
    ] {
        let req = CreateWorkSessionRequest {
            project_id: Some(p.id.clone()),
            harness: Some(h.into()),
            preset: Some(preset.into()),
            model_connection: Some(choice.into()),
            prompt: Some("Demo".into()),
            ..Default::default()
        };
        assert!(mgr.create_session("owner", req).await.is_err());
    }
    assert!(mgr.list_sessions(10).unwrap().is_empty());
    assert!(work_sessions::db_get_profile(&db, &p.id).unwrap().is_none());
    assert_eq!(fixture.calls(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_lane_cannot_change_account_or_destination_between_tool_calls() {
    let scratch = Scratch::new();
    let (mut accounts, fixture) = scratch.accounts(5);
    let path = accounts.db.data_dir().join("eva.toml");
    let raw = format!(
        r#"[[lanes]]
id="demo"
label="Free"
kind="openai"
model="{MODEL}"
base_url="{ENDPOINT}"
api_key_vault="lane:demo"
"#
    );
    let cfg = crate::config::load_config_from_str_checked(&path, &raw)
        .unwrap()
        .config;
    Arc::get_mut(&mut accounts).unwrap().cfg = Arc::new(cfg);
    let id = "lane:demo";
    std::fs::write(&path, &raw).unwrap();
    let vault = Arc::new(MemoryVault::default());
    Arc::get_mut(&mut accounts).unwrap().vault = vault.clone();
    accounts.vault.put(VAULT_SERVICE, id, A).unwrap();
    assert_eq!(
        accounts.report().unwrap()["model_connections"][0]["ready"],
        true
    );
    assert_eq!(vault.reads(), 0, "listing must not open the vault");
    let b = Bridge::start(accounts.clone(), id, "ws_1001001001", HarnessKind::Omp)
        .await
        .unwrap();
    b.enable().unwrap();
    let url = format!("{}/chat/completions", b.base);
    let first = post_model(&url, message()).await;
    assert_eq!(first.0, 200);
    assert!(first.1.contains("tool_calls"));
    accounts.vault.put(VAULT_SERVICE, id, B).unwrap();
    assert_eq!(b.check().await.unwrap_err(), BUSY);
    let mut followup = message();
    followup["messages"]
        .as_array_mut()
        .unwrap()
        .push(json!({"role":"tool","tool_call_id":"call_demo","content":MARKER}));
    assert_eq!(post_model(&url, followup).await.0, 400);
    assert_eq!(fixture.calls(), 1);
    // A verified, explicit new launch gets a new in-memory revision.
    let next = Bridge::start(accounts.clone(), id, "ws_1001001002", HarnessKind::Omp)
        .await
        .unwrap();
    next.enable().unwrap();
    std::fs::write(&path, raw.replace(ENDPOINT, "https://example.com/v1")).unwrap();
    assert!(next.check().await.is_err());
    assert_eq!(
        post_model(&format!("{}/chat/completions", next.base), message())
            .await
            .0,
        400
    );
    assert_eq!(fixture.calls(), 1);
    assert!(!accounts.report().unwrap()["model_connections"][0]["ready"]
        .as_bool()
        .unwrap());
}

#[test]
fn freehand_shared_connection_requires_known_acp_release_without_echoing_input() {
    assert!(freehand::check_version(&json!("0.1.5")).is_ok());
    for version in [
        json!(null),
        json!("0.1.4"),
        json!("0.1.5+unverified"),
        json!({"version":"0.1.5"}),
    ] {
        assert_eq!(
            freehand::check_version(&version).unwrap_err(),
            "This model connection requires FreeHand 0.1.5 with ACP. No prompt was sent."
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn freehand_unsupported_acp_peer_stops_before_creating_a_conversation() {
    use std::{fs, os::unix::fs::PermissionsExt};
    let scratch = Scratch::new();
    let (accounts, fixture) = scratch.accounts(0);
    let connection = accounts.save(accounts.target("Demo", "").unwrap(), A).unwrap();
    let folder = scratch.0.join("project");
    fs::create_dir(&folder).unwrap();
    let bin = scratch.0.join("freehand");
    fs::write(
        &bin,
        r#"#!/bin/sh
IFS= read -r first || exit 1
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentInfo":{"name":"freehand","version":"unsupported-private-value"}}}'
if IFS= read -r second; then touch unexpected; fi
"#,
    )
    .unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
    let mut manager = WorkSessionManager::new(accounts.cfg.clone(), accounts.db.clone());
    manager.accounts = accounts;
    manager.set_test_bin("freehand", bin);
    eva_worklevel::set(
        &manager.db.data_dir(),
        WorkLevel::Turbo,
        eva_worklevel::SetFrom::Computer,
    )
    .unwrap();
    let request = CreateWorkSessionRequest {
        cwd: Some(folder.to_string_lossy().into_owned()),
        harness: Some("freehand".into()),
        model_connection: Some(connection),
        trust_mode: Some("experienced_engineer".into()),
        prompt: Some("Demo".into()),
        ..Default::default()
    };
    let err = Arc::new(manager).create_session("owner", request).await.unwrap_err();
    assert!(matches!(err, work_sessions::WorkSessionError::Conflict {
        code: "driver_start_failed", message
    } if message == "This model connection requires FreeHand 0.1.5 with ACP. No prompt was sent."));
    assert!(!folder.join("unexpected").exists());
    assert_eq!(fixture.calls(), 0);
}

#[test]
fn freehand_checks_load_identity_and_removes_private_endpoints_from_events() {
    let ok = |result: Value| {
        freehand::loaded(&json!({"jsonrpc":"2.0","id":2,"result":result}), "current")
    };
    assert!(ok(json!({})));
    assert!(ok(json!({"sessionId":"current"})));
    for v in [
        Value::Null,
        json!(""),
        json!([]),
        json!({"sessionId":"other"}),
        json!({"sessionId":false}),
    ] {
        assert!(!ok(v))
    }
    assert!(!freehand::loaded(
        &json!({"jsonrpc":"2.0","error":{"code":-1},"result":{}}),
        "current"
    ));
    let token = opaque().unwrap();
    let base = format!("http://127.0.0.1:7777/{token}/v1");
    let mut update = json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"current","update":{"title":"Demo","nested":[base,token,{(token.clone()):"private"}]}}});
    assert!(freehand::check_update(&mut update, &base, "current"));
    assert!(update.to_string().contains("Demo"));
    assert!(!update.to_string().contains(&token));
    assert!(!update.to_string().contains("127.0.0.1"));
    assert!(!freehand::check_update(&mut update, &base, "other"));
    let mut response = json!({"jsonrpc":"2.0","id":5,"result":{}});
    assert!(!freehand::check_update(&mut response, &base, "current"));
    response["result"]["stopReason"] = json!("end_turn");
    assert!(freehand::check_update(&mut response, &base, "current"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opencode_relay_sends_one_stable_session_header_and_never_forwards_child_headers() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let upstream = format!("http://{}", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<HeaderMap>>> = Arc::default();
    let record = Arc::clone(&seen);
    let app = Router::new().route(
        "/chat/completions",
        post(move |headers: HeaderMap| {
            let record = Arc::clone(&record);
            async move {
                record.lock().unwrap().push(headers);
                (
                    [("content-type", "text/event-stream")],
                    "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                )
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    struct ForwardTo(String);
    impl Provider for ForwardTo {
        fn check(&self, _: &str) -> Result<()> { Ok(()) }
        fn exchange(&self, _: &str, _: &str) -> Result<String> { unreachable!() }
        fn chat(&self, _: &str, _: Value) -> ChatResult { unreachable!() }
        fn compatible_chat(
            &self,
            saved: &crate::local::SharedProviderRecord,
            key: &str,
            body: Value,
            session: Option<&str>,
        ) -> ChatResult {
            let payload = serde_json::to_vec(&body).unwrap();
            let less_thinking = native::thinks_less(&body);
            let request = compatible_request(
                saved,
                &format!("{}/chat/completions", self.0),
                key,
                session,
                payload.len(),
            );
            accept_chat(send_once(request, payload), ChatEndpoint::Compatible, less_thinking)
        }
    }

    let scratch = Scratch::new();
    let (mut accounts, _) = scratch.accounts(0);
    Arc::get_mut(&mut accounts).unwrap().provider = Arc::new(ForwardTo(upstream.clone()));

    let save = |accounts: &Accounts, base_url: &str| {
        let id = Uuid::new_v4().simple().to_string();
        let rec = crate::local::SharedProviderRecord {
            account_id: None,
            vault_slot: format!("lane:{id}"),
            label: format!("Demo {}", &id[..8]),
            id,
            provider: "openai_compat".into(),
            model: "demo-model".into(),
            base_url: base_url.into(),
            reasoning_effort: String::new(),
            created_at: String::new(),
            keyless: false,
            enabled: true,
        };
        crate::local::save_shared_provider(&accounts.db, "owner", &rec, A, false, false).unwrap();
        format!("shared:{}", rec.id)
    };
    let post_spoofed = |base: &str| {
        let url = format!("{base}/chat/completions");
        tokio::task::spawn_blocking(move || {
            let body = json!({"model": "demo-model", "stream": true, "messages": [{"role": "user", "content": "Demo"}]});
            match ureq::post(&url)
                .timeout(Duration::from_secs(60))
                .set("x-opencode-session", "child-header")
                .send_json(body)
            {
                Ok(r) | Err(ureq::Error::Status(_, r)) => (r.status(), r.into_string().unwrap()),
                Err(e) => panic!("{e}"),
            }
        })
    };
    let is_session_id = |value: &str| {
        value.len() == 32 && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    let session_of = |h: &HeaderMap| {
        h.get(eva_harness::OPENCODE_SESSION_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };

    let zen = save(&accounts, "https://opencode.ai/inference/v1");
    let b1 = Bridge::start(accounts.clone(), &zen, "ws_1234567890", HarnessKind::Omp).await.unwrap();
    b1.enable().unwrap();
    assert_eq!(post_spoofed(&b1.base).await.unwrap().0, 200);
    assert_eq!(post_spoofed(&b1.base).await.unwrap().0, 200);
    // The session id stays stable across turns of the same relay session.
    b1.disable();
    b1.enable().unwrap();
    assert_eq!(post_spoofed(&b1.base).await.unwrap().0, 200);
    b1.close();

    let go = save(&accounts, "https://opencode.ai/inference/go/v1");
    let b2 = Bridge::start(accounts.clone(), &go, "ws_abcdef1234", HarnessKind::Omp).await.unwrap();
    b2.enable().unwrap();
    assert_eq!(post_spoofed(&b2.base).await.unwrap().0, 200);
    b2.close();

    let others = [
        "https://api.example.com/v1",
        "https://sub.opencode.ai/inference/v1",
        "https://opencode.ai.example.com/v1",
        "https://example.com/opencode.ai/v1",
    ];
    for (idx, base_url) in others.iter().enumerate() {
        let id = save(&accounts, base_url);
        let ws = format!("ws_{idx:010x}");
        let bridge = Bridge::start(accounts.clone(), &id, &ws, HarnessKind::Omp).await.unwrap();
        bridge.enable().unwrap();
        assert_eq!(post_spoofed(&bridge.base).await.unwrap().0, 200, "{base_url}");
        bridge.close();
    }

    // Plain HTTP to opencode.ai never gets the header even if a session id is passed.
    let plain_http = crate::local::SharedProviderRecord {
        account_id: None,
        vault_slot: String::new(),
        label: "Plain".into(),
        id: "plain".into(),
        provider: "openai_compat".into(),
        model: "demo-model".into(),
        base_url: "http://opencode.ai/inference/v1".into(),
        reasoning_effort: String::new(),
        created_at: String::new(),
        keyless: false,
        enabled: true,
    };
    let endpoint = format!("{upstream}/chat/completions");
    tokio::task::spawn_blocking(move || {
        let req = compatible_request(&plain_http, &endpoint, A, Some("eva-key-check"), 2);
        assert_eq!(send_once(req, b"{}".to_vec()).unwrap().status(), 200);
    })
    .await
    .unwrap();

    let recorded = seen.lock().unwrap().clone();
    assert_eq!(recorded.len(), 5 + others.len());
    let zen_id = session_of(&recorded[0]).expect("OpenCode Zen sends x-opencode-session");
    assert!(is_session_id(&zen_id), "{zen_id}");
    assert_ne!(zen_id, "child-header");
    assert_eq!(session_of(&recorded[1]).as_deref(), Some(zen_id.as_str()));
    assert_eq!(session_of(&recorded[2]).as_deref(), Some(zen_id.as_str()));
    assert!(recorded[0]
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ua| ua.starts_with("Eva/")));

    let go_id = session_of(&recorded[3]).expect("OpenCode Go sends x-opencode-session");
    assert!(is_session_id(&go_id), "{go_id}");
    assert_ne!(go_id, zen_id);

    for (base_url, headers) in others.iter().zip(&recorded[4..4 + others.len()]) {
        assert!(session_of(headers).is_none(), "unexpected header for {base_url}");
    }
    assert!(session_of(recorded.last().unwrap()).is_none(), "plain HTTP must not send header");
    server.abort();
}
