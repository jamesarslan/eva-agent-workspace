use super::*;
use crate::{approvals_exec, chat_route, config::ChatEngine};
use eva_plugins::MemoryVault;
use std::sync::atomic::{AtomicBool, Ordering};
use tempfile::TempDir;

fn probe(session: &mut Claude<'_>, tools: Value) -> Result<Value, String> {
    let cancel = AtomicBool::new(false);
    let noop = |_: &str, _: &str, _: Option<&str>| {};
    let mut out = Vec::new();
    session.start(&mut out)?;
    let server =
        json!({"name":"eva_fixture","source":"dynamic","status":"connected","tools":tools});
    for (i, payload) in [json!({}), json!({"mcpServers":[server]})]
        .into_iter()
        .enumerate()
    {
        assert!(!String::from_utf8_lossy(&out).contains("private question"));
        let frame = json!({"type":"control_response","response":{"request_id":format!("eva-{i}"),
            "subtype":"success","response":payload}});
        out.clear();
        session.handle(&mut out, &frame, "private question", &noop, &cancel)?;
    }
    Ok(serde_json::from_slice(&out).unwrap())
}

#[tokio::test]
async fn claude_waits_for_selected_tools_before_sending_the_question() {
    let f = Fixture::new(CliAgentKind::Claude, true).await;
    f.grant();
    let turn = f
        .turn()
        .select(PluginSelection::All, "chat")
        .unwrap()
        .unwrap();
    for tools in [json!([]), json!(null), json!([{"name":"not_selected"}])] {
        let mut session = Claude::new(&turn, vec!["eva_fixture".into()]);
        assert!(probe(&mut session, tools).is_err());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn named_cli_plugins_keep_the_checked_profile_and_model_and_stop_if_the_turn_changes() {
    use crate::agent_profiles;
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    for engine in [CliAgentKind::Claude, CliAgentKind::Codex] {
        let f = Fixture::new(engine, true).await;
        f.grant();
        let (key, provider, script) = match engine {
            CliAgentKind::Claude => (
                "CLAUDE_CONFIG_DIR",
                "claude.ai",
                r#"
test "$*" = "auth status --json"
test -d "$CLAUDE_CONFIG_DIR"
printf '{"loggedIn":true,"authMethod":"claude.ai","configDirectory":"%s","email":"example"}\n' "$CLAUDE_CONFIG_DIR"
"#,
            ),
            CliAgentKind::Codex => (
                "CODEX_HOME",
                "chatgpt",
                r#"
test "$*" = "app-server --listen stdio://"
test -d "$CODEX_HOME"
IFS= read -r line
echo '{"id":1,"result":{"userAgent":"sample"}}'
IFS= read -r line
IFS= read -r line
echo '{"id":2,"result":{"userId":"example","account":{"type":"chatgpt","planType":"plus"}}}'
"#,
            ),
            _ => unreachable!(),
        };
        let bin = f._root.path().join(engine.id());
        fs::write(&bin, format!("#!/bin/sh\nset -eu\n{script}")).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        let db = &f.db;
        let c = db.open_conn().unwrap();
        agent_profiles::init(&c).unwrap();
        let profile = "vp_55555555555555555555555555555555";
        agent_profiles::seed_test(db, profile, engine.id(), provider, "example");
        c.execute(
            "INSERT INTO agent_choices (id,model,preferred) VALUES (?1,'fixture',0)",
            [profile],
        )
        .unwrap();
        let signed = agent_profiles::acquire(
            &Default::default(),
            db,
            profile,
            engine.id(),
            Some(bin.clone()),
        )
        .await
        .unwrap();
        let mut turn = f
            .turn()
            .select(PluginSelection::All, "chat")
            .unwrap()
            .unwrap();
        turn.profile = Some(signed.id());
        assert!(!turn.still_allowed());
        c.execute(
            "UPDATE messages SET route_profile=?1 WHERE turn_id='turn'",
            [profile],
        )
        .unwrap();
        assert!(turn.still_allowed());
        let mut command = Command::new(&bin);
        signed.bind(&mut command).unwrap();
        let (mut args, _) = super::super::build_cli_command_args(
            engine,
            &bin,
            "chat",
            eva_worklevel::WorkLevel::Safe,
            "sample",
        );
        signed.apply_model(None, &mut args).unwrap();
        turn.with_cli(&mut args, &std::env::current_exe().unwrap())
            .unwrap();
        let path = eva_plugins::profiles::profile_dir(&db.data_dir(), profile, false).unwrap();
        assert!(command
            .get_envs()
            .any(|(k, v)| k == key && v == Some(path.as_os_str())));
        assert!(!args.iter().any(|a| a.contains(profile)));
        assert!(!path.join("mcp.json").exists() && !path.join("config.toml").exists());
        if engine == CliAgentKind::Codex {
            assert!(args.windows(2).any(|a| a == ["--model", "fixture"]));
        }
    }
}

#[tokio::test]
async fn claude_permission_is_one_use_and_rechecks_revocation_stop_timeout_and_chat() {
    for action in ["approve", "revoke", "stop", "timeout", "deny", "finished"] {
        let f = Fixture::new(CliAgentKind::Claude, true).await;
        f.grant();
        let mut turn = f
            .turn()
            .select(PluginSelection::All, "chat")
            .unwrap()
            .unwrap();
        if action == "timeout" {
            turn.timeout = Duration::from_millis(15);
        }
        let mut session = Claude::new(&turn, vec!["eva_fixture".into()]);
        assert_eq!(
            probe(&mut session, json!([{"name":"inspect_page"}])).unwrap()["message"]["content"],
            "private question"
        );
        let cancel = AtomicBool::new(false);
        let init = json!({"type":"system","subtype":"init",
            "mcp_servers":[{"name":"eva_fixture","status":"connected"}]});
        let mut response = Vec::new();
        let noop = |_: &str, _: &str, _: Option<&str>| {};
        assert!(!session
            .handle(&mut response, &init, "", &noop, &cancel)
            .unwrap());
        let mut frame = json!({"type":"control_request","request_id":"r1",
            "request":{"subtype":"can_use_tool","tool_name":"mcp__eva_fixture__inspect_page",
                "mcp_server":{"name":"eva_fixture","source":"dynamic"},"tool_use_id":"call1","input":{"page":"guide\u{202e}"}}});
        for (i, key, val) in [
            (0, "tool_name", json!("Bash")),
            (1, "input", json!({"password":"example"})),
            (
                2,
                "mcp_server",
                json!({"name":"eva_fixture","source":"user"}),
            ),
        ] {
            let mut other = frame.clone();
            other["request_id"] = json!(format!("forbidden{i}"));
            other["request"][key] = val;
            assert!(session
                .handle(&mut response, &other, "", &noop, &cancel)
                .unwrap());
            assert_eq!(
                serde_json::from_slice::<Value>(&response).unwrap()["response"]["response"]
                    ["behavior"],
                "deny"
            );
            response.clear();
        }
        assert!(f.db.list_approvals(10).unwrap().is_empty());
        let respond = |stage: &str, _: &str, id: Option<&str>| {
            if stage != "approval" {
                return;
            }
            let id = id.unwrap();
            let card = f.db.get_approval(id).unwrap().unwrap();
            assert!(card.title.contains("inspect_page") && card.body.contains("guide<U+202E>") && !card.action_payload_json.contains('\u{202e}'));
            assert!(approvals_exec::session_allow_target(&card).is_none());
            match action {
                "stop" => {
                    cancel.store(true, Ordering::Relaxed);
                    return;
                }
                "timeout" => return,
                "revoke" => {
                    f.store.set_claude_chat_tools(&f.id, &[]).unwrap();
                }
                "finished" => f.db.finish_question("stopped").unwrap(),
                _ => (),
            }
            approvals_exec::decide_with(
                &Default::default(),
                &f.db,
                id,
                action != "deny",
                None,
                &approvals_exec::Decider {
                    actor: "owner".into(),
                    via: "api".into(),
                },
                None,
                None,
            )
            .unwrap();
        };
        assert!(session
            .handle(&mut response, &frame, "", &respond, &cancel)
            .unwrap());
        let value: Value = serde_json::from_slice(&response).unwrap();
        let answer = &value["response"]["response"];
        assert_eq!(
            answer["behavior"] == "allow",
            action == "approve",
            "{action}"
        );
        if action == "approve" {
            assert_eq!(answer["updatedInput"], frame["request"]["input"]);
        }
        if action == "stop" || action == "timeout" {
            assert_eq!(f.db.list_approvals(1).unwrap()[0].status, "expired");
        }
        response.clear();
        frame["request_id"] = json!("r2");
        assert!(session
            .handle(&mut response, &frame, "", &noop, &cancel)
            .unwrap());
        assert_eq!(
            serde_json::from_slice::<Value>(&response).unwrap()["response"]["response"]["behavior"],
            "deny"
        );
        assert_eq!(f.db.list_approvals(10).unwrap().len(), 1);
    }
}

#[tokio::test]
async fn claude_goes_on_without_a_card_only_in_the_chat_where_asking_is_off() {
    for (tool, asking_off, own_turn) in
        [("inspect_page", true, true), ("inspect_page", false, true), ("inspect_page", true, false), ("send_page", true, true)]
    {
        let mut f = Fixture::new(CliAgentKind::Claude, true).await;
        f.store.set_allowed_tools(&f.id, &[tool]).unwrap();
        f.store.set_claude_chat_tools(&f.id, &[tool.to_owned()]).unwrap();
        f.db.direct_chat = own_turn;
        eva_worklevel::set(&f.db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        let scope = crate::asking_off::Scope::chat("eva", "");
        if asking_off {
            f.db.stop_asking(&scope, "local-owner", Default::default()).unwrap();
        }
        let mut turn = f.turn().select(PluginSelection::All, "chat").unwrap().unwrap();
        turn.timeout = Duration::from_millis(30);
        turn.read_only = false;
        let mut session = Claude::new(&turn, vec!["eva_fixture".into()]);
        probe(&mut session, json!([{"name":tool}])).unwrap();
        let cancel = AtomicBool::new(false);
        let noop = |_: &str, _: &str, _: Option<&str>| {};
        let init = json!({"type":"system","subtype":"init","mcp_servers":[{"name":"eva_fixture","status":"connected"}]});
        session.handle(&mut Vec::new(), &init, "", &noop, &cancel).unwrap();
        let ask = json!({"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool",
            "tool_name":format!("mcp__eva_fixture__{tool}"),"mcp_server":{"name":"eva_fixture","source":"dynamic"},
            "tool_use_id":"call1","input":{"page":"guide"}}});
        let mut response = Vec::new();
        session.handle(&mut response, &ask, "", &noop, &cancel).unwrap();
        let answer: Value = serde_json::from_slice(&response).unwrap();
        let goes_on = asking_off && own_turn && tool == "inspect_page";
        assert_eq!(answer["response"]["response"]["behavior"] == "allow", goes_on, "{tool} {asking_off} {own_turn}");
        assert_eq!(f.db.list_approvals(5).unwrap().is_empty(), goes_on);
        assert_eq!(f.db.asking_state(&scope).unwrap()["allowed_count"], i64::from(goes_on));
    }
}

struct Fixture {
    _root: TempDir,
    store: PluginStore<MemoryVault>,
    id: String,
    db: EvaDb,
    engine: CliAgentKind,
}

impl Fixture {
    async fn new(engine: CliAgentKind, explicit: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let state = crate::tests::offline_state(&root.path().join("data"));
        approvals_exec::init_schema(&state.db).unwrap();
        let store =
            PluginStore::with_default_catalog(state.db.data_dir(), MemoryVault::new()).unwrap();
        let id = store
            .save_unassigned_account(
                "playwright",
                "Docs",
                &Default::default(),
                &Default::default(),
            )
            .unwrap()
            .id;
        store
            .set_allowed_tools(&id, &["inspect_page", "not_selected"])
            .unwrap();
        store
            .set_omp_chat_tools(&id, &["not_selected".into()])
            .unwrap();
        store
            .set_pi_chat_tools(&id, &["not_selected".into()])
            .unwrap();
        let agent = match engine {
            CliAgentKind::Claude => ChatEngine::Claude,
            CliAgentKind::Codex => ChatEngine::Codex,
            _ => unreachable!(),
        };
        let mut choice =
            json!({"agent":engine.id(),"profile_id":"default","confirm_history":false});
        if explicit {
            choice["plugins"] = json!({"accounts":[id]});
        }
        let route = chat_route::prepare(
            &state,
            &Default::default(),
            true,
            Some(serde_json::from_value(choice).unwrap()),
            Some(agent),
            Some(0),
            None,
        )
        .await
        .unwrap();
        let db = state
            .db
            .claim_turn(
                "eva",
                "",
                "turn",
                "Read the guide",
                Some(0),
                agent,
                route.as_ref(),
            )
            .unwrap();
        Self {
            _root: root,
            store,
            id,
            db,
            engine,
        }
    }

    fn turn(&self) -> Turn<'_> {
        Turn {
            db: &self.db,
            dot: "eva",
            thread: "",
            id: "turn",
            engine: self.engine,
            profile: None,
            timeout: Duration::from_secs(3),
            project: None,
            read_only: true,
            accounts: vec![],
        }
    }

    fn grant(&self) {
        let tools = &["inspect_page".to_owned()];
        match self.engine {
            CliAgentKind::Claude => self.store.set_claude_chat_tools(&self.id, tools),
            CliAgentKind::Codex => self.store.set_codex_chat_tools(&self.id, tools),
            _ => unreachable!(),
        }
        .unwrap();
    }
}

#[tokio::test]
async fn vendor_cli_plugins_require_both_chat_and_engine_consent_and_preserve_user_settings() {
    for engine in [CliAgentKind::Claude, CliAgentKind::Codex] {
        let f = Fixture::new(engine, false).await;
        f.grant();
        assert!(f
            .turn()
            .select(PluginSelection::All, "chat")
            .unwrap()
            .is_none());
        let f = Fixture::new(engine, true).await;
        assert!(f.turn().select(PluginSelection::All, "chat").is_err());
        f.grant();
        assert!(f.turn().select(PluginSelection::None, "chat").is_err());
        assert!(f.turn().select(PluginSelection::All, "plan").is_err());
        let t = f
            .turn()
            .select(PluginSelection::All, "chat")
            .unwrap()
            .unwrap();
        assert!(t.still_allowed());
        let cli = std::env::current_exe().unwrap();
        let configure = || {
            let mut args = vec![
                "exec".into(),
                "--model".into(),
                "fixture".into(),
                "-".into(),
            ];
            t.with_cli(&mut args, &cli).unwrap();
            let config = match engine {
                CliAgentKind::Codex => {
                    assert_eq!(args[1], "-c");
                    assert_eq!(args[3..], ["--model", "fixture", "-"]);
                    let data = toml::from_str::<toml::Value>(&args[2]).unwrap();
                    serde_json::to_value(&data["mcp_servers"]).unwrap()
                }
                CliAgentKind::Claude => {
                    assert!(args.contains(&"--strict-mcp-config".into()));
                    assert!(args
                        .windows(2)
                        .any(|w| w == ["--permission-prompt-tool", "stdio"]));
                    serde_json::from_str::<Value>(args.last().unwrap()).unwrap()["mcpServers"]
                        .clone()
                }
                _ => unreachable!(),
            };
            assert!(!args.iter().any(|arg| arg.contains("not_selected")
                || arg.contains("allowedTools")
                || arg.contains("ignore-user-config")
                || arg.contains("--trust")));
            let servers = config.as_object().unwrap();
            assert_eq!(servers.len(), 1);
            let (name, server) = servers.iter().next().unwrap();
            assert!(name.starts_with("eva_") && name.len() == 20);
            assert_eq!(server["command"], json!(cli));
            assert_eq!(
                server["args"],
                json!([
                    "mcp",
                    "serve",
                    format!("--{}-plugins-only", engine.id()),
                    f.id,
                    "--chat-tools=inspect_page",
                    "--read-only"
                ])
            );
            if engine == CliAgentKind::Codex {
                assert_eq!(server["enabled_tools"], json!(["inspect_page"]));
                assert_eq!(server["required"], true);
            }
            name.clone()
        };
        assert_ne!(configure(), configure());
        f.db.finish_question("stopped").unwrap();
        assert!(!t.still_allowed());
    }
}
