use super::*;
use crate::db::EvaDb;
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
        implicit: false,
        confirm_history,
    }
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
        Some(CHAT_CHANGED)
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
        Some(CHAT_CHANGED)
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
test "$*" = "--profile $OMP_PROFILE --offline --provider openai-codex -p --no-session --mode json"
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
            api: None,
            implicit: false,
            selected: Some(
                agent_profiles::acquire(&cfg, db, first, "omp", Some(omp.clone()))
                    .await
                    .unwrap(),
            ),
            confirm_history: false,
        };
        let mut next = Route {
            api: None,
            implicit: false,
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
