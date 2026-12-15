use super::process::{Device, Server};
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

pub(super) fn headers() -> HeaderMap {
    let mut h = HeaderMap::new();
    for (k, v) in [
        ("origin", "http://127.0.0.1:8137"),
        ("host", "127.0.0.1:8137"),
        ("sec-fetch-site", "same-origin"),
        ("x-eva-local-desktop", "review"),
    ] {
        h.insert(k, v.parse().unwrap());
    }
    h
}

#[tokio::test]
async fn desktop_endpoint_checks_owner_query_and_app_input_before_starting_any_server() {
    use crate::{config::EvaConfig, db::EvaDb, local::RealLocalProvider};
    use std::sync::Arc;
    let temp = tempfile::tempdir().unwrap();
    let db = EvaDb::open(temp.path().join("eva.db")).unwrap();
    let control = |cfg: EvaConfig, query, action| {
        let cfg = Arc::new(cfg);
        let provider = Arc::new(RealLocalProvider::with_data_dir(cfg.clone(), db.data_dir()));
        let state = LocalState {
            cfg,
            db: Some(db.clone()),
            provider,
        };
        let peer = Some(Extension(ConnectInfo("127.0.0.1:1234".parse().unwrap())));
        handle(
            State(state),
            peer,
            headers(),
            RawQuery(query),
            Ok(Json(Named(action))),
        )
    };
    let mut restricted = EvaConfig::default();
    restricted.server.cf_access_allowed_emails = vec!["owner@example.com".into()];
    assert_eq!(
        control(restricted, None, Input::Status {}).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        control(EvaConfig::default(), Some("extra".into()), Input::Status {})
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let status = control(EvaConfig::default(), None, Input::Status {}).await;
    assert_eq!(status.status(), StatusCode::OK);
    let pasted = format!("{} {}", "Bearer", "Abcd1234".repeat(2));
    let refused = control(EvaConfig::default(), None, Input::Activate { app: pasted }).await;
    let body = axum::body::to_bytes(refused.into_body(), 1024)
        .await
        .unwrap();
    let message: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(message["error"], BAD);
    assert!(!db.data_dir().join("plugin-adapters").exists());
}

#[test]
fn desktop_requires_owner_browser_origin_and_loopback_without_forwarding() {
    let peer = Some("127.0.0.1:3214".parse().unwrap());
    assert!(direct(peer, &headers()));
    for (header, value) in [("user-agent", "Example Mobile"), ("sec-ch-ua-mobile", "?1")] {
        let mut h = headers();
        h.insert(header, value.parse().unwrap());
        assert!(!direct(peer, &h));
    }
    assert!(!direct(None, &headers()));
    assert!(!direct(Some("192.0.2.3:1234".parse().unwrap()), &headers()));
    for key in ["origin", "host", "sec-fetch-site", "x-eva-local-desktop"] {
        let mut h = headers();
        h.remove(key);
        assert!(!direct(peer, &h));
    }
    for key in [
        "forwarded",
        "x-forwarded-host",
        "x-forwarded-for",
        "cf-connecting-ip",
        "cf-access-authenticated-user-email",
        "x-real-ip",
        "via",
        "origin",
    ] {
        let mut h = headers();
        h.append(key, "value".parse().unwrap());
        assert!(!direct(peer, &h));
    }
    for (host, valid) in [
        ("localhost:81", true),
        ("[::1]:81", true),
        ("localhost.example.com", false),
        ("example.com@127.0.0.1", false),
        ("192.0.2.2", false),
        ("127.0.0.1:123/extra", false),
    ] {
        let mut h = headers();
        h.insert("host", host.parse().unwrap());
        h.insert("origin", format!("https://{host}").parse().unwrap());
        assert_eq!(direct(peer, &h), valid, "{host}");
    }
}

#[test]
fn desktop_has_only_named_operations_and_no_freeform_code_or_app_path() {
    for invalid in [
        r#"{"action":"check","code":"example"}"#,
        r#"{"action":"check","app":"Calculator"}"#,
        r#"{"action":"activate","app":"One","app":"Two"}"#,
        r#"["activate","One"]"#,
        r#"{"action":"activate","app":"One","allow":true}"#,
        r#"{"action":"run_code"}"#,
        r#"{"action":"count_windows","app":"One","command":"example"}"#,
        r#"{"action":"install","profile":"other"}"#,
        r#"{"action":"install","action":"repair"}"#,
    ] {
        assert!(
            serde_json::from_str::<Named<Input>>(invalid).is_err(),
            "{invalid}"
        );
    }
    for name in [
        "",
        "9",
        "  Notes",
        "App  ",
        "/Applications/Demo.app",
        r"C:\Demo.exe",
        "https://example.com",
        "com.example.demo",
        "sk-key",
        "Notes\n",
        "Demo'); inspect('",
        "Calculator\u{202e}",
        "App []",
        "Fifty characters in this very long application name",
    ] {
        assert!(!Action::Count(name).valid(), "{name:?}");
    }
    assert!(Action::Activate("Demo 2").valid());
    assert!(Action::Count("Anteckningar").valid());
}

#[test]
fn desktop_profile_is_fresh_and_has_no_system_credentials_or_launch_overrides() {
    let path = tempfile::tempdir().unwrap();
    let cmd = process::profile(Path::new("node"), Path::new("entry"), path.path());
    let cmd = cmd.as_std();
    assert_eq!(cmd.get_current_dir(), Some(path.path()));
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        ["entry", "--profile", "cua-mcp"]
    );
    let env = cmd
        .get_envs()
        .filter_map(|(k, v)| Some((k.to_str()?, v?.to_str()?)))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(env["DSH_CUA_CONSENT"], "elicit");
    assert_eq!(env["DSH_PERMISSION_MODE"], "read-only");
    for key in [
        "DSH_HOME",
        "DSH_CUA_WORKSPACE",
        "HOME",
        "APPDATA",
        "USERPROFILE",
        "TMP",
    ] {
        assert!(Path::new(env[key]).starts_with(path.path()));
    }
    for key in [
        "DSH_API_KEY",
        "DEEPSEEK_API_KEY",
        "EVA_API_BEARER_TOKEN",
        "NODE_OPTIONS",
        "NODE_PATH",
        "EVA_HOME",
    ] {
        assert!(!env.contains_key(key));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Scenario {
    Check,
    Count,
    Activate,
    Mismatch,
    ExtraField,
    SecondPrompt,
    NoPrompt,
    Waiting,
    InvalidText,
    NoProvider,
}

pub(super) struct Fixture {
    scenario: Scenario,
    prompts: AtomicUsize,
    decisions: std::sync::Mutex<Vec<bool>>,
    servers: std::sync::Mutex<Vec<JoinHandle<Vec<Value>>>>,
    open: Notify,
}

impl Fixture {
    pub(super) fn new(scenario: Scenario, allow: Vec<bool>) -> Self {
        Self {
            scenario,
            prompts: AtomicUsize::new(0),
            decisions: std::sync::Mutex::new(allow),
            servers: std::sync::Mutex::new(vec![]),
            open: Notify::new(),
        }
    }
    async fn run(&self) -> Result<Value, &'static str> {
        let action = match self.scenario {
            Scenario::Check | Scenario::NoProvider => None,
            Scenario::Activate => Some(Action::Activate("Calculator")),
            _ => Some(Action::Count("Calculator")),
        };
        perform(Path::new("unused"), action, self).await
    }
    pub(super) async fn responses(&self) -> Vec<Value> {
        let tasks = std::mem::take(&mut *self.servers.lock().unwrap());
        let mut responses = vec![];
        for task in tasks {
            responses.extend(task.await.unwrap());
        }
        responses
    }
}

impl Device for Fixture {
    async fn start(&self, _: &Path) -> Result<Server, &'static str> {
        let (client, server) = tokio::io::duplex(8192);
        let (reader, writer) = tokio::io::split(client);
        self.servers
            .lock()
            .unwrap()
            .push(tokio::spawn(simulate(server, self.scenario)));
        Ok(Server {
            input: Box::pin(writer),
            output: BufReader::new(Box::pin(reader)),
            child: None,
        })
    }
    async fn confirm(&self, action: Action<'_>) -> bool {
        assert_eq!(action.parts().0, "Calculator");
        self.prompts.fetch_add(1, Ordering::SeqCst);
        self.open.notify_one();
        if self.scenario == Scenario::Waiting {
            std::future::pending::<()>().await;
        }
        self.decisions.lock().unwrap().remove(0)
    }
}

async fn read(io: &mut BufReader<DuplexStream>) -> Value {
    let mut line = String::new();
    if io.read_line(&mut line).await.unwrap() == 0 {
        return Value::Null;
    }
    serde_json::from_str(&line).unwrap()
}

async fn write(io: &mut BufReader<DuplexStream>, mut value: Value) {
    value["jsonrpc"] = json!("2.0");
    io.get_mut()
        .write_all(format!("{value}\n").as_bytes())
        .await
        .unwrap();
}

fn challenge(with_saved: bool) -> Value {
    let (detail, options) = if with_saved {
        ("Once allowed, the agent can view and operate this app. You can manage app permissions anytime in plugin settings.",json!(["Allow for this session","Deny","Always allow","Always deny"]))
    } else {
        (
            "Once allowed, the agent can view and operate this app for this session.",
            json!(["Allow for this session", "Deny"]),
        )
    };
    json!({"method":"elicitation/create", "id":3,"params":{"mode":"form",
        "message":format!("Allow computer use to launch if needed, read, capture, and control Calculator?\n\n{detail}"),
        "requestedSchema":{"required":["decision"],"type":"object","properties":{
            "decision":{"type":"string","title":"Decision","enum":options}}}}})
}

async fn simulate(socket: DuplexStream, scenario: Scenario) -> Vec<Value> {
    let mut io = BufReader::new(socket);
    let init = read(&mut io).await;
    assert_eq!(
        init["params"]["capabilities"],
        json!({"elicitation":{"form":{}}})
    );
    write(&mut io,json!({"id":1,"result":{"protocolVersion":"2025-11-25","serverInfo":{"name":"dsh_cua","version":desktop::VERSION}}})).await;
    assert_eq!(read(&mut io).await["method"], "notifications/initialized");
    assert_eq!(read(&mut io).await["method"], "tools/list");
    let mut tools =
        json!([{"name":"cua_get_api_reference"},{"name":"cua_reset"},{"name":"cua_run_code"}]);
    if scenario == Scenario::NoProvider {
        tools.as_array_mut().unwrap().pop();
    }
    write(&mut io, json!({"id":2,"result":{"tools":tools}})).await;
    let call = read(&mut io).await;
    if scenario == Scenario::NoProvider {
        assert!(call.is_null());
        return vec![];
    }
    assert_eq!(call["method"], "tools/call");
    let mut answers = vec![];
    let result = if scenario == Scenario::Check {
        assert_eq!(
            call["params"],
            json!({"name":"cua_get_api_reference","arguments":{}})
        );
        "getApp getWindows activate"
    } else {
        assert_eq!(call["params"]["name"], "cua_run_code");
        let code = call["params"]["arguments"]["code"].as_str().unwrap();
        assert!(code.starts_with(r#"const app = await cua.getApp("Calculator");"#));
        assert_eq!(code.contains(".activate()"), scenario == Scenario::Activate);
        assert_eq!(
            code.contains(".getWindows()).length"),
            scenario != Scenario::Activate
        );
        assert!(!code.contains("Screenshot"));
        if scenario != Scenario::NoPrompt {
            let mut question = challenge(scenario != Scenario::Activate);
            if scenario == Scenario::Mismatch {
                question["params"]["message"] = json!(question["params"]["message"]
                    .as_str()
                    .unwrap()
                    .replace("Calculator", "Other"));
            }
            if scenario == Scenario::ExtraField {
                question["params"]["requestedSchema"]["properties"]["key"] =
                    json!({"type":"string"});
            }
            write(&mut io, question).await;
            let response = read(&mut io).await;
            if scenario == Scenario::Waiting {
                assert!(response.is_null());
                return vec![];
            }
            assert_eq!(response["id"], 3);
            answers.push(response["result"].clone());
            if response["result"]["action"] != "accept" {
                return answers;
            }
            if scenario == Scenario::SecondPrompt {
                write(&mut io, challenge(true)).await;
                answers.push(read(&mut io).await["result"].clone());
                return answers;
            }
        }
        match scenario {
            Scenario::InvalidText => "eva-result=4\nprivate window title",
            Scenario::Activate => "eva-result=1\n",
            _ => "eva-result=4\n",
        }
    };
    write(
        &mut io,
        json!({"id":3,"result":{"content":[{"type":"text","text":result}]}}),
    )
    .await;
    let mut extra = String::new();
    io.read_to_string(&mut extra).await.unwrap();
    assert!(extra.is_empty());
    answers
}

#[tokio::test]
async fn desktop_check_never_runs_code_and_missing_native_provider_fails() {
    let check = Fixture::new(Scenario::Check, vec![]);
    assert_eq!(
        check.run().await.unwrap()["tools"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(check.responses().await.is_empty());
    let missing = Fixture::new(Scenario::NoProvider, vec![]);
    assert_eq!(missing.run().await, Err(BROKEN));
    assert!(missing.responses().await.is_empty());
}

#[tokio::test]
async fn desktop_requires_fresh_user_decision_per_action_and_no_persistent_grant() {
    let count = Fixture::new(Scenario::Count, vec![true, false]);
    assert_eq!(count.run().await.unwrap()["windows"], 4);
    assert_eq!(count.run().await, Err(DENIED));
    let accept = json!({"action":"accept","content":{"decision":"Allow for this session"}});
    assert_eq!(
        count.responses().await,
        vec![accept.clone(), json!({"action":"decline"})]
    );
    assert_eq!(count.prompts.load(Ordering::SeqCst), 2);
    let activate = Fixture::new(Scenario::Activate, vec![true]);
    assert_eq!(activate.run().await.unwrap()["dispatched"], true);
    assert_eq!(activate.responses().await, vec![accept]);
}

#[tokio::test]
async fn desktop_declines_mismatches_extra_and_repeated_prompts_and_rejects_raw_results() {
    for scenario in [
        Scenario::Mismatch,
        Scenario::ExtraField,
        Scenario::NoPrompt,
        Scenario::SecondPrompt,
    ] {
        let fake = Fixture::new(scenario, vec![true]);
        assert_eq!(fake.run().await, Err(UNEXPECTED));
        let answers = fake.responses().await;
        assert_eq!(
            fake.prompts.load(Ordering::SeqCst),
            usize::from(scenario == Scenario::SecondPrompt)
        );
        if scenario != Scenario::NoPrompt {
            assert_eq!(answers.last(), Some(&json!({"action":"decline"})));
        }
    }
    let invalid = Fixture::new(Scenario::InvalidText, vec![true]);
    assert_eq!(invalid.run().await, Err(FAILED));
    assert_eq!(invalid.responses().await.len(), 1);
}

#[tokio::test]
async fn desktop_cancel_drops_pending_prompt_and_closes_stdio_without_grant() {
    let fake = Fixture::new(Scenario::Waiting, vec![]);
    tokio::select! {
        _=fake.open.notified()=>{},
        _=fake.run()=>panic!("the prompt was waiting for a decision"),
    }
    assert!(fake.responses().await.is_empty());
}
