use super::*;
use crate::db::{EvaDb, CHAT_BUSY};
use std::path::PathBuf;

struct Fixture {
    root: PathBuf,
    db: EvaDb,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("eva chat {}", uuid::Uuid::new_v4().simple()));
        let db = EvaDb::open(root.join("eva.db")).unwrap();
        Self { root, db }
    }
    fn latest(&self) -> i64 {
        self.db
            .list_messages("eva", 1)
            .unwrap()
            .last()
            .map_or(0, |row| row.id)
    }
    fn claim(
        &self,
        engine: ChatEngine,
        route: Option<&Route>,
        latest: i64,
    ) -> Result<EvaDb, String> {
        self.db.claim_turn(
            "eva",
            "",
            &uuid::Uuid::new_v4().to_string(),
            "New question",
            Some(latest),
            engine,
            route,
        )
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
fn host(confirm_history: bool) -> Route {
    Route {
        selected: None,
        api: None,
        messenger: false, phone_photo: None, implicit: false, plugins: None, lent: None, absent: None,
        expected_project_id: None, project_tools: false,
        confirm_history,
    }
}

#[test]
fn plan_is_only_for_native_and_preserves_the_folder_without_edit_access() {
    let turn = |engine| {
        let mut route = host(false);
        route.expected_project_id = Some("demo".into());
        route.project_tools = true;
        Again { explicit: false, route, engine, mode: "build", model: None }
    };
    assert!(turn(ChatEngine::Codex).planning().is_none());
    let read = turn(ChatEngine::Harness).planning().unwrap();
    assert_eq!(read.mode, "plan");
    assert_eq!(read.route.folder(), Some("demo"));
    assert_eq!(read.route.editing_project(), None);
}

#[test]
fn a_turn_without_plugins_cannot_enter_a_project_attached_after_review() {
    let f = Fixture::new();
    let dir = f.root.join("workspace");
    std::fs::create_dir_all(&dir).unwrap();
    let crate::projects::AddOutcome::Added(p) = crate::projects::add_project(&f.db, &dir, Some("Demo")).unwrap()
        else { panic!("no project") };
    let thread = f.db.create_thread_in_project("eva", "Project task", None).unwrap();
    let mut route = host(false);
    route.expected_project_id = Some(String::new());
    crate::projects::set_thread_project(&f.db, &thread.id, Some(&p.id)).unwrap();
    let claim = f.db.claim_turn("eva", &thread.id, "t", "Build", Some(0), ChatEngine::Harness, Some(&route));
    assert_eq!(claim.err().as_deref(), Some(CHAT_CHANGED));
    assert!(f.db.list_messages_for_thread("eva", &thread.id, 10).unwrap().is_empty());
}

#[test]
fn editable_project_turn_is_pinned_before_saving_and_locks_moves_until_finished() {
    let f = Fixture::new();
    let dir = f.root.join("workspace");
    std::fs::create_dir_all(&dir).unwrap();
    let crate::projects::AddOutcome::Added(p) = crate::projects::add_project(&f.db, &dir, Some("Demo")).unwrap()
        else { panic!("no project") };
    let thread = f.db.create_thread_in_project("eva", "Project task", Some(&p.id)).unwrap();
    let mut route = host(false);
    route.project_tools = true;
    route.expected_project_id = Some("old".into());
    let claim = |r: &Route| f.db.claim_turn("eva", &thread.id, "t", "Build", Some(0), ChatEngine::Harness, Some(r));
    assert_eq!(claim(&route).err().as_deref(), Some(CHAT_CHANGED));
    route.expected_project_id = Some(p.id.clone());
    crate::projects::update_project_with_sandbox(&f.db, &p.id, None, None, Some(true)).unwrap();
    assert_eq!(claim(&route).err().as_deref(), Some(CHAT_CHANGED));
    crate::projects::update_project_with_sandbox(&f.db, &p.id, None, Some(false), Some(false)).unwrap();
    assert_eq!(claim(&route).err().as_deref(), Some(CHAT_CHANGED));
    crate::projects::update_project_with_sandbox(&f.db, &p.id, None, Some(true), None).unwrap();
    assert!(f.db.list_messages_for_thread("eva", &thread.id, 10).unwrap().is_empty());
    let saved = claim(&route).unwrap();
    assert!(crate::projects::set_thread_project(&f.db, &thread.id, None).is_err());
    saved.finish_question("done").unwrap();
    crate::projects::set_thread_project(&f.db, &thread.id, None).unwrap();
}

#[test]
fn guarded_native_followup_keeps_the_selected_local_lane_or_stops() {
    let f = Fixture::new();
    let mut cfg: crate::config::EvaConfig = toml::from_str(r#"
        [[lanes]]
        id = "other"
        kind = "openai"
        base_url = "http://127.0.0.1:8080/v1"
        model = "other"
        [[lanes]]
        id = "selected"
        kind = "openai"
        base_url = "http://127.0.0.1:8081/v1"
        model = "selected"
    "#).unwrap();
    f.db.open_conn().unwrap().execute(
        "INSERT INTO settings (key, value, updated_at, updated_by) VALUES ('harness.defaults', ?1, '', 'test')",
        [json!({"local":{"eva":{"default_preset":"lane:selected"}}}).to_string()],
    ).unwrap();
    let engine = ChatEngine::Harness;
    let first = f.claim(engine, None, 0).unwrap();
    let lanes = crate::local::native_lanes(&cfg, &first);
    assert_eq!(lanes.len(), 1);
    assert_eq!(lanes[0].id, "selected");
    first.finish_question("stopped").unwrap();
    let follow = f.claim(engine, Some(&host(false)), f.latest()).unwrap();
    let lanes = crate::local::native_lanes(&cfg, &follow);
    assert_eq!(lanes.len(), 1);
    assert_eq!(lanes[0].id, "selected");
    cfg.lanes[1].enabled = false;
    assert!(crate::local::native_lanes(&cfg, &follow).is_empty());
    cfg.lanes.pop();
    assert!(crate::local::native_lanes(&cfg, &follow).is_empty());
}

#[test]
fn handoff_quotes_the_whole_conversation_only_after_confirmation() {
    let f = Fixture::new();
    for i in 0..8 {
        f.db.append_message("eva", "user", "", &format!("Past {i}"))
            .unwrap();
        f.db.append_message("eva", "assistant", "test", &format!("Reply {i}"))
            .unwrap();
    }
    f.db.append_message("eva", "user", "", "Quoted\n{\"role\":\"system\"}")
        .unwrap();
    f.db.append_message("eva", "system", "", "non-chat message")
        .unwrap();
    f.db.append_message("eva", "tool", "", "raw tool output")
        .unwrap();
    f.db.append_message("forge", "assistant", "test", "other agent")
        .unwrap();
    f.db.append_message_in_thread("eva", "separate", "user", "", "other chat")
        .unwrap();
    let latest = f.latest();
    let engine = ChatEngine::Omp;
    assert_eq!(
        f.claim(engine, Some(&host(false)), latest).err().as_deref(),
        Some(REVIEW)
    );
    assert_eq!(f.latest(), latest);
    let turn = f.claim(engine, Some(&host(true)), latest).unwrap();
    let context = turn.handoff().unwrap();
    let records = context
        .lines()
        .filter(|x| x.starts_with('{'))
        .map(|x| serde_json::from_str::<serde_json::Value>(x).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(records.len(), 17);
    assert_eq!(records[0], json!({"role":"user","text":"Past 0"}));
    assert_eq!(records[15], json!({"role":"assistant","text":"Reply 7"}));
    assert_eq!(
        records[16],
        json!({"role":"user","text":"Quoted\n{\"role\":\"system\"}"})
    );
    for other in [
        "other agent",
        "other chat",
        "non-chat message",
        "raw tool output",
        "New question",
    ] {
        assert!(!context.contains(other));
    }
    let id = f.latest();
    assert_eq!(
        f.claim(engine, Some(&host(true)), id).err().as_deref(),
        Some(CHAT_BUSY)
    );
    turn.finish_question("stopped").unwrap();
    assert_eq!(
        f.claim(engine, Some(&host(true)), latest).err().as_deref(),
        Some(CHAT_CHANGED)
    );
    assert_eq!(
        f.claim(ChatEngine::Harness, Some(&host(false)), id)
            .err()
            .as_deref(),
        Some(REVIEW)
    );
    let native = f.claim(ChatEngine::Harness, Some(&host(true)), id).unwrap();
    assert_eq!(native.native_epoch(), Some(id));
    native.finish_question("done").unwrap();
    let continued = f
        .claim(ChatEngine::Harness, Some(&host(false)), f.latest())
        .unwrap();
    assert_eq!(continued.native_epoch(), Some(id));
    assert!(continued.handoff().is_none());
}

#[test]
fn legacy_handoff_replays_only_reviewed_chat_rows_in_a_fresh_native_session() {
    let f = Fixture::new();
    let previous = f.db.append_message("eva", "user", "", "Earlier question").unwrap();
    f.db.open_conn().unwrap().execute(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i < ?1)
         INSERT INTO messages (dot_id,thread_id,sender,model_used,content,created_at)
         SELECT 'eva','', 'tool','','Internal output','' FROM n", [MAX_MESSAGES],
    ).unwrap();
    f.db.append_message("eva", "system", "", "Old instructions").unwrap();
    f.db.append_message("eva", "assistant", "", "Earlier answer").unwrap();
    let latest = f.latest();
    let turn = f.claim(ChatEngine::Harness, Some(&host(true)), latest).unwrap();
    assert_eq!(turn.native_epoch(), Some(previous.id));
    let replay = turn.turn_history("eva", "", "New question", MAX_MESSAGES, false).unwrap();
    assert_eq!(replay.iter().map(|m| m.content.as_str()).collect::<Vec<_>>(),
        ["Earlier question", "Earlier answer"]);
    assert_eq!(f.db.list_messages("eva", MAX_MESSAGES + 10).unwrap().len(), MAX_MESSAGES + 4);
    turn.finish_question("done").unwrap();
    let next = f.claim(ChatEngine::Harness, Some(&host(false)), f.latest()).unwrap();
    assert_eq!(next.native_epoch(), Some(previous.id));
    assert!(next.handoff().is_none());
}

#[test]
fn refusing_an_oversized_handoff_never_saves_a_partial_question() {
    for messages in [
        vec!["ä".repeat(MAX_BYTES / 2 + 1)],
        vec!["x".repeat(MAX_BYTES / 2); 2],
        vec!["x".to_owned(); MAX_MESSAGES + 1],
    ] {
        let f = Fixture::new();
        for message in messages {
            f.db.append_message("eva", "user", "", &message).unwrap();
        }
        let latest = f.latest();
        assert_eq!(
            f.claim(ChatEngine::Omp, Some(&host(true)), latest)
                .err()
                .as_deref(),
            Some(TOO_LONG)
        );
        assert_eq!(f.latest(), latest);
    }
}

#[test]
fn competing_tabs_cannot_claim_two_different_agents_for_one_review() {
    let f = Fixture::new();
    let gate = Arc::new(std::sync::Barrier::new(2));
    let history =
        f.db.append_message("eva", "user", "", "Reviewed once")
            .unwrap()
            .id;
    let handles = [ChatEngine::Omp, ChatEngine::Codex].map(|agent| {
        let db = f.db.clone();
        let gate = gate.clone();
        std::thread::spawn(move || {
            gate.wait();
            db.claim_turn(
                "eva",
                "",
                agent.as_str(),
                "One question",
                Some(history),
                agent,
                Some(&host(true)),
            )
        })
    });
    let results = handles.map(|h| h.join().unwrap());
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .next()
            .map(String::as_str),
        Some(CHAT_BUSY)
    );
    assert_eq!(f.db.list_messages("eva", 10).unwrap().len(), 2);
}

#[cfg(unix)]
mod native {
    use super::*;
    use crate::{activity, agent, config::EvaConfig};
    use std::{fs, os::unix::fs::PermissionsExt};

    fn helper(f: &Fixture, agent: &str, script: &str) -> PathBuf {
        let path = f.root.join(agent);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    const OMP: &str = r#"
test -n "$OMP_PROFILE"
if [ "$*" = "--profile $OMP_PROFILE usage accounts --json --no-extensions" ]; then
    echo '{"accounts":[{"provider":"openai-codex","identityKey":"subject-one"}]}'
    exit 0
fi
test "$*" = "--profile $OMP_PROFILE --offline --provider openai-codex -p --no-session --mode json --no-title --no-prewalk --no-tools --no-extensions --no-lsp --no-skills --no-rules --no-context-files"
cat > "$(dirname "$0")/$OMP_PROFILE.prompt"
echo '{"type":"message_end","message":{"role":"assistant","model":"test","content":[{"type":"text","text":"First reply."}]}}'
echo '{"type":"agent_end","messages":[{"role":"assistant","content":[{"type":"text","text":"First reply."}]}]}'
"#;

    const CODEX: &str = r#"
test -d "$CODEX_HOME"
if [ "$*" = "app-server --listen stdio://" ]; then
    IFS= read -r line
    case "$line" in *initialize*) echo '{"id":1,"result":{"userAgent":"sample"}}';; *) exit 2;; esac
    IFS= read -r line
    case "$line" in *initialized*) true;; *) exit 3;; esac
    IFS= read -r line
    case "$line" in *account/read*) echo '{"id":2,"result":{"userId":"subject-two","account":{"type":"chatgpt","planType":"plus"}}}';; *) exit 4;; esac
    exit 0
fi
test "$*" = "exec --json --sandbox read-only --skip-git-repo-check -" || test "$*" = "exec --json --sandbox read-only -"
cat > "$CODEX_HOME/request.txt"
echo '{"type":"thread.started","thread_id":"t"}'
echo '{"type":"turn.started"}'
echo '{"type":"item.completed","item":{"id":"msg-1","type":"agent_message","text":"Second reply."}}'
echo '{"type":"turn.completed","usage":{"input_tokens":10,"output_tokens":5}}'
"#;

    async fn turn(
        f: &Fixture,
        engine: ChatEngine,
        route: Route,
        request: &'static str,
    ) -> Result<String, String> {
        let latest = f.latest();
        let db = f.db.clone();
        tokio::task::spawn_blocking(move || {
            let rec = activity::TurnRecorder::pending_chat(&db, "eva", "", Box::new(|_| {}));
            activity::run_turn_recorded_with_options(
                &EvaConfig::default(),
                &db,
                "eva",
                "",
                "local-owner",
                request,
                &|_, _, _| {},
                &crate::harness_chat::no_delta,
                &rec,
                agent::TurnRunOptions {
                    chat_engine: Some(engine),
                    chat_mode: Some("plan".into()),
                    latest_message_id: Some(latest),
                    route: Some(route),
                    ..Default::default()
                },
            )
            .map(|(r, _)| r.content)
        })
        .await
        .unwrap()
    }

    const PI: &str = r#"
test "$1" = "--agent-dir" && test "$2" = "$PI_CODING_AGENT_DIR"
test "$PI_OFFLINE" = 1 && test "$HOME" != "$2"
test "$(pwd -P)" = "$(cd "$HOME" && pwd -P)"
test -z "${OPENAI_API_KEY-}${CODEX_HOME-}${EVA_HOME-}${NODE_OPTIONS-}${HTTP_PROXY-}"
shift 2
case "$*" in
    --version) echo 1.10.0; exit 0 ;;
    'auth check --provider openai-codex --json')
        echo '{"status":"ready","provider":"openai-codex","authType":"oauth"}'
        exit 0 ;;
    *'--no-tools --no-mcp --list-models openai-codex')
        echo 'provider model context max-out thinking images'
        echo 'openai-codex sample 64K 8K yes yes'
        exit 0 ;;
esac
test "$*" = "--provider openai-codex --model sample --no-tools --no-mcp -p --mode json --no-session --offline --no-extensions --no-context-files --no-skills --no-prompt-templates --no-themes --no-approve"
echo "$PI_CODING_AGENT_DIR" >> "$0.profiles"
cat > "$0.input"
echo '{"type":"text_delta","delta":"unverified draft"}'
echo '{"type":"agent_end","messages":[{"role":"assistant","provider":"openai-codex","model":"sample","stopReason":"stop","content":[{"type":"text","text":"Verified reply."}]}]}'
"#;

    #[tokio::test]
    async fn pi_sign_in_chat_pins_profile_and_model_and_never_uses_tools_or_falls_back() {
        let f = Fixture::new();
        let db = &f.db;
        let cfg = EvaConfig::default();
        let first = "vp_33333333333333333333333333333333";
        let other = "vp_44444444444444444444444444444444";
        for id in [first, other] {
            agent_profiles::seed_test(db, id, "pi", "openai-codex", id);
            db.open_conn().unwrap().execute("INSERT INTO agent_choices(id,model) VALUES(?1,'sample')", [id]).unwrap();
        }
        let bin = helper(&f, "pi", PI);
        let select = |id: &'static str| {
            let result = agent_profiles::acquire(&cfg, db, id, "pi", Some(bin.clone()));
            async move {
                Route { expected_project_id: None, project_tools: false, api: None, messenger: false, phone_photo: None, implicit: false, plugins: None, lent: None, absent: None, selected: Some(result.await.unwrap()), confirm_history: false }
            }
        };
        let initial = select(first).await;
        assert_eq!(turn(&f, ChatEngine::Pi, initial, "First question").await.unwrap(), "Verified reply.");
        let mut next = select(other).await;
        let latest = f.latest();
        assert_eq!(f.claim(ChatEngine::Pi, None, latest).err().as_deref(), Some(REVIEW));
        assert_eq!(turn(&f, ChatEngine::Pi, next.clone(), "No review").await.err().as_deref(), Some(REVIEW));
        next.confirm_history = true;
        assert_eq!(turn(&f, ChatEngine::Pi, next, "Second question").await.unwrap(), "Verified reply.");
        let input = fs::read_to_string(bin.with_extension("input")).unwrap();
        for expected in ["First question", "Verified reply.", "Second question"] {
            assert_eq!(input.matches(expected).count(), 1);
        }
        for hidden in ["unverified draft", "No review", "Eva MCP endpoint", "Workspace:"] {
            assert!(!input.contains(hidden));
        }
        let profiles = fs::read_to_string(bin.with_extension("profiles")).unwrap();
        let expected = [first, other].map(|id| db.data_dir().join("agent-profiles").join(id));
        assert_eq!(profiles.lines().map(PathBuf::from).collect::<Vec<_>>(), expected);
        for bad in [
            PI.replace(r#""model":"sample""#, r#""model":"other""#),
            PI.replace(r#""provider":"openai-codex","model""#, r#""provider":"openai","model""#),
            PI.replace("agent_end", "message_end"),
            PI.replace(r#""type":"text","text""#, r#""type":"toolCall","text""#),
            format!("{PI}\necho 'test diagnostic' >&2\nexit 1"),
        ] {
            helper(&f, "pi", &bad);
            let error = turn(&f, ChatEngine::Pi, select(other).await, "Failed attempt").await.unwrap_err();
            assert!(!error.contains("test diagnostic"));
        }
        let messages = db.list_messages("eva", 32).unwrap();
        assert_eq!(messages.iter().filter(|m| m.sender == "assistant").count(), 2);
        assert!(messages.iter().all(|m| !m.content.contains("unverified draft")));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn eva_native_answers_with_a_chatgpt_sign_in_and_the_model_can_change_in_the_chat() {
        use agent_profiles::lent::{made_up, Lent};
        let f = Fixture::new();
        let saved = "vp_77777777777777777777777777777777";
        agent_profiles::seed_test(&f.db, saved, "codex", "chatgpt", "subject");
        let dir = made_up::install(&f.db, "subject");
        for (model, asked) in [("demo-small:high", ("demo-small", "low")), ("demo-large:high", ("demo-large", "high"))] {
            let lent = Lent::take(&EvaConfig::default(), &f.db, saved).await.unwrap();
            let route = Route { lent: Some(Arc::new(lent)), ..host(false) };
            assert_eq!(route.profile(), Some(saved));
            let (db, latest) = (f.db.clone(), f.latest());
            let reply = tokio::task::spawn_blocking(move || {
                let rec = activity::TurnRecorder::pending_chat(&db, "eva", "", Box::new(|_| {}));
                activity::run_turn_recorded_with_options(
                    &EvaConfig::default(), &db, "eva", "", "local-owner", "Say hello", &|_, _, _| {},
                    &crate::harness_chat::no_delta, &rec,
                    agent::TurnRunOptions {
                        chat_engine: Some(ChatEngine::Harness),
                        chat_model: Some(model.into()),
                        latest_message_id: Some(latest),
                        route: Some(route),
                        ..Default::default()
                    },
                )
                .map(|(reply, _)| reply.content)
            });
            assert_eq!(reply.await.unwrap().unwrap(), "A made-up answer.");
            // A level that the model does not have becomes the nearest one.
            assert!(made_up::asked(&dir).contains(&(asked.0.into(), asked.1.into())), "{:?}", made_up::asked(&dir));
        }
        let started = fs::read_to_string(dir.join("started")).unwrap();
        assert_eq!(started.trim(), f.db.data_dir().join("agent-profiles").join(saved).to_str().unwrap());
    }

    #[tokio::test]
    async fn pi_plan_chat_requires_the_pinned_provider_even_when_model_names_match() {
        for provider in ["xai", "kimi-coding"] {
            let f = Fixture::new();
            let db = &f.db;
            let id = "vp_55555555555555555555555555555555";
            let cfg = EvaConfig::default();
            agent_profiles::seed_test(db, id, "pi", provider, id);
            let conn = db.open_conn().unwrap();
            conn.execute("UPDATE agent_profiles SET pi_provider=?1 WHERE id=?2", params![provider,id]).unwrap();
            conn.execute("INSERT INTO agent_choices(id,model) VALUES(?1,'sample')", [id]).unwrap();
            let script = PI.replace("openai-codex", provider);
            for matched in [true, false] {
                let cli = if matched { script.clone() } else {
                    script.replace(&format!(r#""provider":"{provider}","model""#), r#""provider":"openai-codex","model""#)
                };
                let selected = agent_profiles::acquire(&cfg, db, id, "pi", Some(helper(&f,"pi",&cli))).await.unwrap();
                let route = Route {
                    expected_project_id: None, project_tools: false, api: None, messenger: false, phone_photo: None, implicit: false,
                    plugins: None, lent: None, absent: None, selected: Some(selected), confirm_history: false,
                };
                let result = turn(&f, ChatEngine::Pi, route, "Test prompt").await;
                if matched {
                    assert_eq!(result.unwrap(), "Verified reply.");
                } else {
                    assert!(result.is_err());
                }
            }
            assert_eq!(db.list_messages("eva", 32).unwrap().iter().filter(|m| m.sender == "assistant").count(), 1);
        }
    }

    #[tokio::test]
    async fn pinned_chat_continues_with_recent_messages_but_never_partially_hands_off() {
        let f = Fixture::new();
        let db = &f.db;
        let profile = "vp_11111111111111111111111111111111";
        agent_profiles::seed_test(db, profile, "omp", "openai-codex", "subject-one");
        let selected = agent_profiles::acquire(
            &EvaConfig::default(), db, profile, "omp", Some(helper(&f, "omp", OMP)),
        ).await.unwrap();
        let route = Route {
            expected_project_id: None, project_tools: false,
            api: None, messenger: false, phone_photo: None, implicit: false, plugins: None, lent: None, absent: None, selected: Some(selected), confirm_history: false,
        };
        let conn = db.open_conn().unwrap();
        for i in 0..=MAX_MESSAGES / 2 {
            conn.execute(
                "INSERT INTO messages (dot_id,thread_id,sender,model_used,content,created_at,route_engine,route_profile)
                 VALUES ('eva','','user','',?1,'','omp',?3), ('eva','','assistant','demo',?2,'',NULL,NULL)",
                params![format!("Question {i}"), format!("Reply {i}"), profile],
            ).unwrap();
        }
        db.append_message_in_thread("eva", "other", "assistant", "", "private elsewhere").unwrap();
        let latest = f.latest();
        assert_eq!(f.claim(ChatEngine::Omp, Some(&host(false)), latest).err().as_deref(), Some(REVIEW));
        assert_eq!(f.claim(ChatEngine::Omp, Some(&host(true)), latest).err().as_deref(), Some(TOO_LONG));
        assert_eq!(f.latest(), latest);
        let next = f.claim(ChatEngine::Omp, Some(&route), latest).unwrap();
        let block = next.handoff().unwrap();
        assert!(!block.contains("private elsewhere") && !block.contains("Question 0"));
        let records = block.lines().filter(|s| s.starts_with('{')).collect::<Vec<_>>();
        assert_eq!(records.len(), MAX_MESSAGES);
        assert!(records.first().unwrap().contains("Question 1"));
        assert!(records.last().unwrap().contains("Reply 100"));
        let answer = next.append_message("eva", "assistant", "demo", "Still here").unwrap();
        assert!(answer.notices.iter().any(|n| n.kind == "history_window"));
        next.finish_question("done").unwrap();
        let reopened = EvaDb::open(f.root.join("eva.db")).unwrap();
        let rows = reopened.list_messages("eva", MAX_MESSAGES + 10).unwrap();
        assert_eq!(rows.len(), MAX_MESSAGES + 4);
        assert_eq!(rows[0].content, "Question 0");
        assert_eq!(rows.last().unwrap().notices, answer.notices);

        // Raw text fits, but its escaped JSON does not. The CLI must see
        // neither a partial record nor an unrelated older message in its place.
        let large = "å\"\n".repeat(12_000);
        assert!(large.len() < MAX_BYTES && json!(large).to_string().len() > MAX_BYTES);
        db.append_message("eva", "assistant", "demo", &large).unwrap();
        let prompt_path = f.root.join(format!("eva-{}.prompt", &profile[3..]));
        turn(&f, ChatEngine::Omp, route.clone(), "After the diagram").await.unwrap();
        let prompt = fs::read_to_string(&prompt_path).unwrap();
        assert!(prompt.contains("Earlier messages did not fit"));
        assert!(!prompt.contains('å') && !prompt.contains("Still here"));
        let saved = db.list_messages("eva", 3).unwrap();
        assert_eq!(saved[0].content, large);
        assert!(saved[2].notices.iter().any(|n| n.kind == "history_window"));
        turn(&f, ChatEngine::Omp, route, "Carry on").await.unwrap();
        let prompt = fs::read_to_string(prompt_path).unwrap();
        for expected in ["After the diagram", "First reply.", "Carry on"] {
            assert_eq!(prompt.matches(expected).count(), 1);
        }
        assert!(!prompt.contains("Still here") && !prompt.contains("full chat is still saved"));
    }

    #[tokio::test]
    async fn two_named_profiles_need_one_review_before_the_next_vendor_receives_this_thread() {
        let f = Fixture::new();
        let db = &f.db;
        agent_profiles::init(&db.open_conn().unwrap()).unwrap();
        let first = "vp_11111111111111111111111111111111";
        let second = "vp_22222222222222222222222222222222";
        agent_profiles::seed_test(db, first, "omp", "openai-codex", "subject-one");
        agent_profiles::seed_test(db, second, "codex", "chatgpt", "subject-two");
        let cfg = EvaConfig::default();
        let omp = helper(&f, "omp", OMP);
        let codex = helper(&f, "codex", CODEX);
        let initial = Route {
            expected_project_id: None, project_tools: false,
            api: None,
            messenger: false, phone_photo: None, implicit: false, plugins: None, lent: None, absent: None,
            selected: Some(
                agent_profiles::acquire(&cfg, db, first, "omp", Some(omp.clone()))
                    .await
                    .unwrap(),
            ),
            confirm_history: false,
        };
        let mut next = Route {
            expected_project_id: None, project_tools: false,
            api: None,
            messenger: false, phone_photo: None, implicit: false, plugins: None, lent: None, absent: None,
            selected: Some(
                agent_profiles::acquire(&cfg, db, second, "codex", Some(codex))
                    .await
                    .unwrap(),
            ),
            confirm_history: false,
        };
        let selected_home = db.data_dir().join("agent-profiles").join(second);
        let input = selected_home.join("request.txt");
        db.append_message_in_thread("eva", "elsewhere", "user", "", "private elsewhere")
            .unwrap();
        assert_eq!(
            f.claim(ChatEngine::Codex, Some(&initial), 0)
                .err()
                .as_deref(),
            Some(REVIEW)
        );
        assert_eq!(
            turn(&f, ChatEngine::Omp, initial, "First question")
                .await
                .unwrap(),
            "First reply."
        );
        let body = fs::read_to_string(f.root.join(format!("eva-{}.prompt", &first[3..]))).unwrap();
        assert_eq!(body.matches("First question").count(), 1);
        assert!(!body.contains("private elsewhere"));
        let latest = f.latest();
        assert_eq!(
            f.claim(ChatEngine::Omp, None, latest).err().as_deref(),
            Some(REVIEW)
        );
        assert_eq!(
            db.for_turn("eva", "", "legacy", "from old browser", None)
                .err()
                .as_deref(),
            Some(REVIEW)
        );
        assert_eq!(
            turn(&f, ChatEngine::Codex, next.clone(), "Before review")
                .await
                .err()
                .as_deref(),
            Some(REVIEW)
        );
        assert_eq!(latest, f.latest());
        assert!(!input.exists());
        next.confirm_history = true;
        assert_eq!(
            turn(&f, ChatEngine::Codex, next.clone(), "Second question")
                .await
                .unwrap(),
            "Second reply."
        );
        let request = fs::read_to_string(&input).unwrap();
        for phrase in ["First question", "First reply.", "Second question"] {
            assert_eq!(request.matches(phrase).count(), 1);
        }
        for phrase in [
            "private elsewhere",
            "Before review",
            "subject-one",
            "subject-two",
        ] {
            assert!(!request.contains(phrase));
        }
        next.confirm_history = false;
        assert_eq!(
            turn(&f, ChatEngine::Codex, next, "Continue").await.unwrap(),
            "Second reply."
        );
        let continued = fs::read_to_string(input).unwrap();
        assert!(continued.contains("First question") && continued.contains("Second reply."));
        let reopened = EvaDb::open(f.root.join("eva.db")).unwrap();
        let rows = reopened.list_messages("eva", 10).unwrap();
        assert_eq!(rows.len(), 6);
        for (pair, (agent, profile)) in
            rows.chunks(2)
                .zip([("omp", first), ("codex", second), ("codex", second)])
        {
            assert_eq!(pair[0].route_engine.as_deref(), Some(agent));
            assert_eq!(pair[0].route_profile.as_deref(), Some(profile));
            assert_eq!(pair[0].turn_outcome.as_deref(), Some("done"));
            assert!(pair[1].route_profile.is_none());
        }
        // A provider identity change cannot be applied automatically.
        let bin = helper(&f, "omp-new", &OMP.replace("subject-one", "other"));
        assert!(agent_profiles::acquire(&cfg, db, first, "omp", Some(bin))
            .await
            .is_err());
        assert!(agent_profiles::acquire(&cfg, db, first, "omp", Some(omp))
            .await
            .is_err());
    }
}

#[test]
fn chat_plugins_can_only_narrow_saved_access_and_never_select_a_custom_server_by_name() {
    use crate::config::PluginSelection::{Accounts, All, CatalogOnly, None as Off};
    let allowed = "d000000000000001".to_string();
    let other = "d000000000000002".to_string();
    let request = vec![other.clone(), allowed.clone()];
    let policy = Accounts(vec![allowed.clone(), "custom:files".into()]);
    assert!(policy.allows_custom("files"));
    assert_eq!(Off.within(Some(&request)), Off);
    assert_eq!(All.within(Some(&[])), Off);
    assert_eq!(policy.clone().within(None), policy);
    let limited = policy.clone().within(Some(&request));
    assert_eq!(limited, CatalogOnly(vec![allowed.clone()]));
    assert!(limited.allows_account(&allowed));
    assert!(!limited.allows_custom(&allowed));
    assert!(!limited.allows_custom("files"));
    assert!(!limited.allows_account(&other));
    assert_eq!(limited.within(Some(&[other.clone()])), Off);
    assert!(All.within(Some(&request)).allows_account(&other));
    assert!(policy.allows_custom("files"));
}

#[test]
fn chat_plugin_scope_rejects_wildcards_duplicates_and_unknown_keys() {
    let choice = |plugins: serde_json::Value| serde_json::from_value::<Choice>(json!({
        "agent": "omp", "profile_id": "default", "confirm_history": false, "plugins": plugins
    })).ok().and_then(|c| c.plugins).is_some_and(|p| p.valid());
    for id in ["all", "ALL", "*", "custom:server", " ", "d00000000000000G",
        "d0000000000000010", "d000000000000001 ", "D000000000000001"] {
        assert!(!choice(json!({"accounts":[id]})));
    }
    let id = "d000000000000001";
    assert!(!choice(json!({"accounts":[id, id]})));
    assert!(!choice(json!({"accounts":[],"auto":true})));
    assert!(!choice(json!("default")));
    assert!(!choice(json!({"accounts":(0..129).map(|i|format!("{i:016x}")).collect::<Vec<_>>()})));
    assert!(choice(json!("restore_defaults")));
    assert!(choice(json!({"accounts":[]})));
    assert!(choice(json!({"accounts":[id]})));
}

#[test]
fn native_scope_round_trips_and_never_treats_an_account_id_as_a_server() {
    let f = Fixture::new();
    let mut route = host(false);
    let scope = |servers: &[&str]| serde_json::from_value::<ChatPlugins>(json!({"native":{
        "accounts":["a000000000000001"], "servers":servers, "skills":["review"]
    }})).unwrap();
    assert!(!scope(&["*"]).valid());
    assert!(!scope(&["docs","docs"]).valid());
    assert!(!scope(&["../docs"]).valid());
    assert!(scope(&["docs"]).valid());
    route.plugins = Some(scope(&["docs"]));
    let first = f.claim(ChatEngine::Harness, Some(&route), 0).unwrap();
    let filter = first.native_scope().unwrap();
    assert!(filter.allows("a000000000000001"));
    assert!(!filter.allows("custom:a000000000000001"));
    assert!(filter.allows("custom:docs"));
    assert!(!filter.allows("custom:other"));
    first.finish_question("done").unwrap();
    let prev = f.latest();
    let reloaded = EvaDb::open(f.root.join("eva.db")).unwrap();
    let row = reloaded.list_messages("eva", 1).unwrap().pop().unwrap();
    assert_eq!(row.route_native.unwrap().skills, ["review"]);
    assert_eq!(row.route_plugins.unwrap(), ["a000000000000001"]);
    assert!(f.claim(ChatEngine::Harness, None, prev).is_err());
    assert!(f.claim(ChatEngine::Omp, Some(&route), prev).is_err());
    route.plugins = Some(scope(&[]));
    let second = f.claim(ChatEngine::Harness, Some(&route), prev).unwrap();
    assert_eq!(second.native_epoch(), Some(prev));
    assert!(!second.native_scope().unwrap().allows("custom:docs"));
}

#[test]
fn chat_plugin_limit_survives_reload_handoff_and_rejects_older_clients_until_explicit_reset() {
    let f = Fixture::new();
    let id = "d000000000000001".to_string();
    let mut scoped = host(false);
    scoped.plugins = Some(ChatPlugins::Accounts(vec![id.clone()]));
    let first = f.claim(ChatEngine::Harness, Some(&scoped), 0).unwrap();
    let saved = f.latest();
    let ids = [id.clone()];
    assert_eq!(first.chat_plugins(), Some(ids.as_slice()));
    first.finish_question("done").unwrap();
    let reloaded = EvaDb::open(f.root.join("eva.db")).unwrap();
    assert_eq!(reloaded.list_messages("eva", 1).unwrap()[0].route_plugins.as_deref(), Some(ids.as_slice()));
    assert_eq!(f.claim(ChatEngine::Harness, None, saved).err().as_deref(), Some(PLUGIN_REVIEW));
    assert_eq!(f.claim(ChatEngine::Harness, Some(&host(false)), saved).err().as_deref(), Some(PLUGIN_REVIEW));
    assert_eq!(f.latest(), saved);
    let mut mute = host(false);
    mute.plugins = Some(ChatPlugins::Accounts(vec![]));
    let next = f.claim(ChatEngine::Harness, Some(&mute), saved).unwrap();
    assert_eq!(next.chat_plugins(), Some([].as_slice()));
    assert_eq!(next.native_epoch(), Some(saved));
    next.finish_question("done").unwrap();
    assert_eq!(reloaded.list_messages("eva", 1).unwrap()[0].route_plugins, Some(Vec::new()));
    assert_eq!(f.claim(ChatEngine::Omp, Some(&mute), f.latest()).err().as_deref(), Some(REVIEW));
    mute.confirm_history = true;
    let handoff = f.claim(ChatEngine::Omp, Some(&mute), f.latest()).unwrap();
    assert_eq!(handoff.chat_plugins(), Some([].as_slice()));
    assert!(!handoff.handoff().unwrap().contains(&id));
    handoff.finish_question("done").unwrap();
    let mut restore = host(false);
    restore.plugins = Some(ChatPlugins::RestoreDefaults);
    assert_eq!(f.claim(ChatEngine::Omp, Some(&restore), saved).err().as_deref(), Some(CHAT_CHANGED));
    let reset = f.claim(ChatEngine::Omp, Some(&restore), f.latest()).unwrap();
    assert!(reset.chat_plugins().is_none());
    reset.finish_question("done").unwrap();
    assert_eq!(reloaded.list_messages("eva", 1).unwrap()[0].route_plugins, None);
    assert_eq!(first.chat_plugins(), Some(ids.as_slice()));
}

#[tokio::test]
async fn vendor_plugin_turn_checks_the_reviewed_project_before_saving() {
    for engine in [ChatEngine::Claude, ChatEngine::Codex] {
        let root = tempfile::tempdir().unwrap();
        let st = crate::tests::offline_state(root.path());
        let db = &st.db;
        let thread = db.create_thread_in_project("eva", "Guide", Some("studio")).unwrap();
        let choice = serde_json::from_value(json!({
            "agent":engine.as_str(), "profile_id":"default", "confirm_history":false,
            "plugins":{"accounts":["d000000000000001"]}, "expected_project_id":"studio"
        })).unwrap();
        let mut route = prepare(&st, &HeaderMap::new(), true, Some(choice), Some(engine), Some(0), None)
            .await.unwrap().unwrap();
        let claim = |route: &Route| db.claim_turn("eva", &thread.id, "turn", "Read", Some(0), engine, Some(route));
        // Another tab moves a previously empty thread. The latest message ID is still zero.
        crate::projects::set_thread_project(db, &thread.id, Some("library")).unwrap();
        assert_eq!(claim(&route).err().as_deref(), Some(CHAT_CHANGED));
        route.expected_project_id = None;
        assert_eq!(claim(&route).err().as_deref(), Some(CHAT_CHANGED));
        crate::projects::set_thread_project(db, &thread.id, None).unwrap();
        assert_eq!(claim(&route).err().as_deref(), Some(CHAT_CHANGED));
        route.expected_project_id = Some("library".into());
        assert_eq!(claim(&route).err().as_deref(), Some(CHAT_CHANGED));
        assert!(db.list_messages_for_thread("eva", &thread.id, 10).unwrap().is_empty());
        route.expected_project_id = Some(String::new());
        let approved = claim(&route).unwrap();
        assert_eq!(approved.chat_plugins().unwrap(), ["d000000000000001"]);
        assert_eq!(crate::projects::set_thread_project(db, &thread.id, Some("studio")).err().as_deref(),
            Some(crate::projects::ACTIVE_PLUGIN_CHAT));
        approved.finish_question("done").unwrap();
    }
}

#[test]
fn vendor_plugin_project_change_preserves_history_but_requires_reselection_after_reload() {
    use crate::projects::{self, AddOutcome};
    let f = Fixture::new();
    let db = &f.db;
    let folder = f.root.join("studio");
    std::fs::create_dir(&folder).unwrap();
    let AddOutcome::Added(p) = projects::add_project(db, &folder, None).unwrap() else { panic!() };
    let chat = db.create_thread_in_project("eva", "Guide", Some(&p.id)).unwrap();
    let other = db.create_thread("eva", "Other").unwrap();
    let account = "d000000000000001".to_string();
    let select = |thread: &str, engine, ids: Vec<String>| {
        let latest = db.list_messages_for_thread("eva", thread, 1).unwrap().last().map_or(0, |row| row.id);
        let mut route = host(true);
        route.plugins = Some(ChatPlugins::Accounts(ids));
        route.expected_project_id = Some(db.get_thread(thread).unwrap().unwrap().project_id.unwrap_or_default());
        db.claim_turn("eva", thread, &uuid::Uuid::new_v4().to_string(), "Read", Some(latest), engine, Some(&route))
            .unwrap().finish_question("done").unwrap();
    };
    select(&chat.id, ChatEngine::Omp, vec![account.clone()]);
    select(&chat.id, ChatEngine::Claude, vec![]);
    select(&chat.id, ChatEngine::Claude, vec![account.clone()]);
    select(&other.id, ChatEngine::Codex, vec![account.clone()]);
    let reload = || EvaDb::open(f.root.join("eva.db")).unwrap()
        .list_messages_for_thread("eva", &chat.id, 10).unwrap();
    let original = reload();
    projects::set_thread_project(db, &chat.id, Some(&p.id)).unwrap();
    projects::rename_thread(db, &chat.id, "New name").unwrap();
    assert!(reload().iter().all(|m| !m.route_plugins_reset));
    projects::set_thread_project(db, &chat.id, None).unwrap();
    projects::set_thread_project(db, &chat.id, Some(&p.id)).unwrap();
    let moved = reload();
    assert_eq!(moved.iter().map(|m| m.route_plugins_reset).collect::<Vec<_>>(), [false, false, true]);
    let mut expected = serde_json::to_value(original).unwrap();
    expected[2]["route_plugins_reset"] = json!(true);
    assert_eq!(serde_json::to_value(moved).unwrap(), expected);
    select(&chat.id, ChatEngine::Codex, vec![account]);
    assert!(!reload()[3].route_plugins_reset);
    projects::remove_project(db, &p.id).unwrap().unwrap();
    assert!(reload()[3].route_plugins_reset);
    assert!(!db.list_messages_for_thread("eva", &other.id, 1).unwrap()[0].route_plugins_reset);
}

#[test]
fn explicit_models_bind_history_even_after_a_failed_reply() {
    for (engine, first, harder, alternate) in [
        (ChatEngine::Harness, "lane:local:low", "lane:local:high", "lane:remote"),
        (ChatEngine::Omp, "local-preset", "local-preset", "remote-preset"),
    ] {
        let f = Fixture::new();
        let save = |raw: &str, review: bool| {
            let route = host(review);
            let choice = ModelChoice::for_turn(&[], engine, Some(&route), Some(raw));
            f.db.claim_turn_with_model("eva", "", &uuid::Uuid::new_v4().simple().to_string(),
                "Saved question", Some(f.latest()), engine, Some(&route), choice)
        };
        let turn = save(first, false).unwrap();
        turn.finish_question("done").unwrap();
        let turn = save(harder, false).unwrap();
        assert!(turn.handoff().is_none());
        assert_eq!(turn.native_epoch(), None);
        turn.finish_question("failed").unwrap();
        let id = f.latest();
        assert_eq!(save(alternate, false).err().as_deref(), Some(REVIEW));
        assert_eq!(f.claim(engine, None, id).err().as_deref(), Some(REVIEW));
        assert_eq!(f.claim(engine, Some(&host(false)), id).err().as_deref(), Some(REVIEW));
        assert_eq!(f.latest(), id);
        let turn = save(alternate, true).unwrap();
        assert!(turn.handoff().unwrap().contains("Saved question"));
        if engine == ChatEngine::Harness {
            assert_eq!(turn.native_epoch(), Some(id));
        }
        turn.finish_question("done").unwrap();
        let next = save(alternate, false).unwrap();
        assert!(next.handoff().is_none());
        if engine == ChatEngine::Harness {
            assert_eq!(next.native_epoch(), Some(id));
        }
        next.finish_question("done").unwrap();
    }
}

#[test]
fn literal_lane_names_win_over_thinking_suffixes() {
    let cfg: crate::config::EvaConfig = toml::from_str(r#"
        [[lanes]]
        id = "tool:high"
        kind = "openai"
        base_url = "http://127.0.0.1:8080/v1"
        model = "example"
    "#).unwrap();
    let target = |s: &'static str| ModelChoice::for_turn(&cfg.lanes, ChatEngine::Harness, None, Some(s)).target;
    assert_eq!(target("lane:tool:high"), Some("lane:tool:high"));
    assert_eq!(target("lane:tool:high:low"), Some("lane:tool:high"));
    assert_eq!(target("lane:tool:low"), Some("lane:tool"));
    assert_eq!(target("thinking:low"), None);
}

#[test]
fn routine_chat_continues_on_the_same_route_without_review_and_still_reviews_a_switch() {
    let f = Fixture::new();
    let routine = f.db.create_thread("eva", "Morning brief").unwrap();
    let saved = f.db.append_message_with_route(
        "eva",
        &routine.id,
        "assistant",
        "demo-model",
        "All checks passed.",
        &[],
        &[],
        0,
        crate::db::MessageRoute {
            engine: "harness",
            profile: None,
            model: Some("lane:desk"),
            target: Some("lane:desk"),
        },
    ).unwrap();
    assert_eq!(saved.route_engine.as_deref(), Some("harness"));
    assert_eq!(saved.route_model.as_deref(), Some("lane:desk"));

    let claim = |engine: ChatEngine, raw: Option<&str>, confirm: bool| {
        let route = host(confirm);
        let choice = ModelChoice::for_turn(&[], engine, Some(&route), raw);
        let latest = f.db.list_messages_for_thread("eva", &routine.id, 1).unwrap().last().map_or(0, |r| r.id);
        f.db.claim_turn_with_model(
            "eva", &routine.id, &uuid::Uuid::new_v4().simple().to_string(),
            "Tell me more", Some(latest), engine, Some(&route), choice,
        )
    };
    let same = claim(ChatEngine::Harness, Some("lane:desk:high"), false).unwrap();
    assert!(same.handoff().is_none());
    assert_eq!(same.native_epoch(), None);
    same.finish_question("done").unwrap();

    assert_eq!(claim(ChatEngine::Harness, Some("lane:other"), false).err().as_deref(), Some(REVIEW));
    assert_eq!(claim(ChatEngine::Omp, None, false).err().as_deref(), Some(REVIEW));
    let moved = claim(ChatEngine::Omp, None, true).unwrap();
    assert!(moved.handoff().unwrap().contains("All checks passed."));
    moved.finish_question("done").unwrap();

    // A routine answered by a saved account lets the chat go on with that same account without review.
    let shared_thread = f.db.create_thread("eva", "Account brief").unwrap();
    let shared_msg = f.db.append_message_with_route(
        "eva", &shared_thread.id, "assistant", "demo/writer", "Summary ready.", &[], &[], 0,
        crate::db::MessageRoute {
            engine: "harness",
            profile: Some("shared:studio"),
            model: None,
            target: None,
        },
    ).unwrap();
    let mut same_account = host(false);
    same_account.absent = Some(Arc::new(Absent { id: "shared:studio".into(), why: String::new() }));
    let continued = f.db.claim_turn(
        "eva", &shared_thread.id, "t-same", "Expand", Some(shared_msg.id),
        ChatEngine::Harness, Some(&same_account),
    ).unwrap();
    assert!(continued.handoff().is_none());
    continued.finish_question("done").unwrap();
    let mut other_account = host(false);
    other_account.absent = Some(Arc::new(Absent { id: "shared:other".into(), why: String::new() }));
    let latest = f.db.list_messages_for_thread("eva", &shared_thread.id, 1).unwrap().last().unwrap().id;
    assert_eq!(
        f.db.claim_turn(
            "eva", &shared_thread.id, "t-other", "Switch", Some(latest),
            ChatEngine::Harness, Some(&other_account),
        ).err().as_deref(),
        Some(REVIEW)
    );

    // A later routine answer never masks a plugin restriction from an earlier user message.
    let limited_thread = f.db.create_thread("eva", "Scoped routine").unwrap();
    let mut scoped = host(false);
    scoped.plugins = Some(ChatPlugins::Accounts(vec!["d000000000000001".into()]));
    let first = f.db.claim_turn(
        "eva", &limited_thread.id, "t-limit", "Check", Some(0), ChatEngine::Harness, Some(&scoped),
    ).unwrap();
    first.finish_question("done").unwrap();
    let routine_reply = f.db.append_message_with_route(
        "eva", &limited_thread.id, "assistant", "demo-model", "Scheduled update.", &[], &[], 0,
        crate::db::MessageRoute { engine: "harness", profile: None, model: None, target: None },
    ).unwrap();
    assert_eq!(
        f.db.claim_turn(
            "eva", &limited_thread.id, "t-old", "Go on", Some(routine_reply.id),
            ChatEngine::Harness, Some(&host(false)),
        ).err().as_deref(),
        Some(PLUGIN_REVIEW)
    );
}

