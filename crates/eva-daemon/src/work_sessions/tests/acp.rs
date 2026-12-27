//! An agent of `acp_agents` in Work, from its start to its end. The agent is the stand-in of the
//! tests there, so this runs on every system.
use super::conversation::idle_after;
use super::*;
use crate::acp_agents::stand_in::{environment, heard, heard_of, program, runs};
use crate::folder_trust::TOOL;

struct Here { home: TestHome, mgr: Arc<WorkSessionManager>, db: EvaDb, project: String }

impl Here {
    fn new(agent: &str, how: &str) -> Self {
        let home = TestHome::new("acp");
        let (mgr, db, project) = test_manager(&home);
        eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
        mgr.set_test_bin(agent, program(&home.0.join("agent"), how));
        Self { home, mgr, db, project }
    }

    fn place(&self) -> PathBuf { self.home.0.join("agent") }

    fn made(&self, name: &str) -> bool { self.home.0.join("example-project").join(name).is_dir() }

    fn request(&self, agent: &str, trust: &str, prompt: Option<&str>) -> CreateWorkSessionRequest {
        CreateWorkSessionRequest {
            project_id: Some(self.project.clone()),
            harness: Some(agent.into()),
            trust_mode: Some(trust.into()),
            prompt: prompt.map(str::to_string),
            ..Default::default()
        }
    }

    async fn start(&self, agent: &str, prompt: Option<&str>) -> Arc<LiveWorkSession> {
        let session = self.mgr.create_session("owner", self.request(agent, "ask", prompt)).await.unwrap();
        self.mgr.get_live(&session.id).unwrap()
    }

    async fn say(&self, live: &LiveWorkSession, text: &str) { self.mgr.send_input("owner", &live.id, "send", text, None).await.unwrap(); }

    fn ends(&self, live: &LiveWorkSession) -> Vec<String> {
        all_events(&self.db, &live.id).iter().filter(|e| e.kind == "turn_end").map(|e| e.payload["status"].as_str().unwrap().to_string()).collect()
    }

    async fn turns(&self, live: &LiveWorkSession, count: usize) { wait_until("the end of the turn", || self.ends(live).len() == count).await; }

    fn text(&self, live: &LiveWorkSession) -> String {
        // At the end of a turn its pieces are saved as one text.
        all_events(&self.db, &live.id).iter().filter_map(|e| match e.kind.as_str() {
            "text_delta" => e.payload["delta"].as_str().map(str::to_string),
            "assistant_text" => e.payload["text"].as_str().map(str::to_string),
            _ => None,
        }).collect()
    }

    fn event(&self, live: &LiveWorkSession, kind: &str) -> Value {
        all_events(&self.db, &live.id).into_iter().rev().find(|e| e.kind == kind).map(|e| e.payload).unwrap_or_default()
    }

    fn says(&self, live: &LiveWorkSession, state: &str) -> Option<Value> {
        all_events(&self.db, &live.id).into_iter().rev().map(|e| e.payload).find(|p| p["state"] == state)
    }

    fn modes(&self) -> Vec<Value> { heard_of(&self.place(), "session/set_config_option").into_iter().map(|frame| frame["params"]["value"].clone()).collect() }
}

fn card(live: &LiveWorkSession) -> Option<PendingApproval> { live.inner.lock().unwrap().pending_approvals.first().cloned() }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_answers_shows_its_plan_and_price_and_goes_on_later() {
    let mut here = Here::new("qwen", "works");
    let live = here.start("qwen", Some("hello")).await;
    here.turns(&live, 1).await;
    assert_eq!(here.text(&live), "Grüezi mitenand", "with the words that came late");
    assert_eq!((here.ends(&live), here.modes()), (vec!["end_turn".to_string()], vec![json!("default")]));
    assert_eq!(here.event(&live, "todo_update")["items"], json!([{"content": "Say hello", "status": "completed"}]));
    let usage = here.says(&live, "omp_usage").unwrap();
    assert_eq!((&usage["cost"], &usage["context"]["percent"]), (&json!(0.25), &json!(50.0)));
    wait_until("rest", || here.mgr.get_session(&live.id).unwrap().status == "idle").await;
    assert!(runs(&here.place()), "it stays open between two messages");
    let env = environment(&here.place());
    assert_eq!((&env["EVA_WORK_LEVEL"], &env["EVA_API_BEARER_TOKEN"]), (&json!("balanced"), &Value::Null));
    here.say(&live, "hello again").await;
    here.turns(&live, 2).await;

    // Eva stops and starts again.
    here.mgr.stop_agents().await;
    assert!(!runs(&here.place()), "nothing of the agent is left");
    assert_eq!(heard_of(&here.place(), "session/close").len(), 1);
    recover_interrupted(&here.db).unwrap();
    here.mgr = Arc::new(WorkSessionManager::new(Arc::new(EvaConfig::default()), here.db.clone()));
    here.mgr.set_test_bin("qwen", program(&here.place(), "works"));
    here.mgr.resume_session("owner", &live.id).await.unwrap();
    let again = here.mgr.get_live(&live.id).unwrap();
    here.say(&again, "and once more").await;
    here.turns(&again, 3).await;
    assert_eq!(heard_of(&here.place(), "session/load")[0]["params"]["sessionId"], "talk-1");
    assert!(!here.text(&again).contains("an old answer") && here.says(&again, "context_lost").is_none());
    here.mgr.end_session("owner", &live.id).await.unwrap();
    let place = here.place();
    wait_until("the end of the agent", move || !runs(&place)).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_step_waits_for_the_person_and_no_answer_lasts() {
    let here = Here::new("qwen", "works");
    let live = here.start("qwen", Some("run it")).await;
    wait_until("the card", || card(&live).is_some()).await;
    let ask = card(&live).unwrap();
    assert_eq!((ask.tool_name.as_str(), ask.command.as_deref()), ("bash", Some("mkdir made")));
    assert_eq!(here.mgr.get_session(&live.id).unwrap().status, "needs_you");
    assert!(!here.made("made"));
    assert!(live.working_model().private, "a hosted judge hears nothing of it without a yes");
    here.mgr.decide_approval("owner", &live.id, &ask.request_id, "allow").await.unwrap();
    here.turns(&live, 1).await;
    assert!(here.made("made") && card(&live).is_none());
    let begins: Vec<Value> = all_events(&here.db, &live.id).into_iter().filter(|e| e.kind == "tool_start").map(|e| e.payload["args"].clone()).collect();
    assert_eq!(begins, [json!({"command": "mkdir made"})], "shown once, and with its command");
    let end = here.event(&live, "tool_end");
    assert_eq!((&end["tool_name"], &end["result"], &end["is_error"]), (&json!("bash"), &json!("the result"), &json!(false)));
    let answers: Vec<Value> = heard(&here.place()).into_iter().filter(|frame| frame.get("method").is_none()).collect();
    assert_eq!(answers[0]["result"]["outcome"]["optionId"], "yes", "never the lasting yes");

    // Two at once, and each gets its own answer.
    std::fs::remove_dir(here.home.0.join("example-project/made")).unwrap();
    here.say(&live, "run two").await;
    wait_until("both cards", || live.inner.lock().unwrap().pending_approvals.len() == 2).await;
    let both = live.inner.lock().unwrap().pending_approvals.clone();
    for ask in both {
        let answer = if ask.command.as_deref() == Some("mkdir more") { "allow" } else { "deny" };
        here.mgr.decide_approval("owner", &live.id, &ask.request_id, answer).await.unwrap();
    }
    here.turns(&live, 2).await;
    assert!(here.made("more") && !here.made("made"));
    here.mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stop_and_a_step_that_is_taken_back_leave_no_card() {
    let here = Here::new("kimi", "works");
    let live = here.start("kimi", Some("run it")).await;
    wait_until("the card", || card(&live).is_some()).await;
    let old = card(&live).unwrap();
    here.mgr.interrupt("owner", &live.id).await.unwrap();
    here.turns(&live, 1).await;
    assert_eq!(here.ends(&live), ["cancelled"]);
    assert!(card(&live).is_none() && !here.made("made"));
    assert!(here.mgr.decide_approval("owner", &live.id, &old.request_id, "allow").await.is_err());
    assert_eq!(heard_of(&here.place(), "session/cancel").len(), 1);

    here.say(&live, "take it back").await;
    here.turns(&live, 2).await;
    assert!(here.says(&live, "ui_cancelled").is_some() && card(&live).is_none());
    // It works on after both.
    here.say(&live, "hello").await;
    here.turns(&live, 3).await;
    here.mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_question_with_fields_gets_its_answer() {
    let here = Here::new("kimi", "works");
    let live = here.start("kimi", Some("ask me")).await;
    let question = || live.inner.lock().unwrap().pending_questions.first().cloned();
    wait_until("the question", || question().is_some()).await;
    let asked = question().unwrap();
    assert_eq!((asked.method.as_str(), asked.text.as_str()), ("form", "Which one?"));
    assert_eq!(asked.fields.as_ref().unwrap()[0].options.len(), 2);
    here.mgr.answer_question("owner", &live.id, &asked.request_id, &json!({"data": {"colour": "blue"}})).await.unwrap();
    here.turns(&live, 1).await;
    assert_eq!(here.text(&live), r#"{"action":"accept","content":{"colour":"blue"}}"#);
    here.mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_access_and_the_model_of_the_session_reach_the_agent() {
    let here = Here::new("kimi", "works");
    let request = CreateWorkSessionRequest { agent_model: Some("maker/big".into()), ..here.request("kimi", "strict", Some("run it")) };
    let live = here.mgr.get_live(&here.mgr.create_session("owner", request).await.unwrap().id).unwrap();
    // The way that only reads. What it asks for there still goes to the person.
    wait_until("the card", || card(&live).is_some()).await;
    assert!(here.modes().contains(&json!("plan")) && here.modes().contains(&json!("maker/big")), "{:?}", here.modes());
    here.mgr.decide_approval("owner", &live.id, &card(&live).unwrap().request_id, "deny").await.unwrap();
    here.turns(&live, 1).await;
    here.mgr.end_session("owner", &live.id).await.unwrap();

    let gone = CreateWorkSessionRequest { agent_model: Some("gone".into()), ..here.request("kimi", "ask", Some("hello")) };
    let before = heard_of(&here.place(), "session/prompt").len();
    let started = here.mgr.create_session("owner", gone).await;
    let why = match started {
        Err(why) => format!("{why:?}"),
        Ok(session) => {
            wait_until("the refusal", || here.mgr.get_session(&session.id).unwrap().last_error.is_some()).await;
            here.mgr.get_session(&session.id).unwrap().last_error.unwrap()
        }
    };
    assert!(why.contains("does not offer the model gone"), "{why}");
    assert_eq!(heard_of(&here.place(), "session/prompt").len(), before);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_cannot_only_read_or_is_not_signed_in_does_not_start() {
    for (agent, how, trust, says) in [
        ("goose", "works", "strict", "Goose has no way of working that only reads"),
        ("copilot", "signed-out", "ask", "GitHub Copilot is not signed in on this computer. Sign in with its own command: copilot login"),
    ] {
        let here = Here::new(agent, how);
        let why = match here.mgr.create_session("owner", here.request(agent, trust, Some("hello"))).await {
            Err(why) => format!("{why:?}"),
            Ok(session) => {
                wait_until("the refusal", || here.mgr.get_session(&session.id).unwrap().last_error.is_some()).await;
                here.mgr.get_session(&session.id).unwrap().last_error.unwrap()
            }
        };
        assert!(why.contains(says), "{why}");
        assert!(heard_of(&here.place(), "session/prompt").is_empty() && heard_of(&here.place(), "authenticate").is_empty());
        if how == "signed-out" { assert!(!runs(&here.place()), "a refused start leaves nothing behind"); }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_breaks_down_says_why_and_a_lost_conversation_is_told() {
    let here = Here::new("kimi", "works");
    let live = here.start("kimi", Some("hello")).await;
    here.turns(&live, 1).await;
    here.say(&live, "break down").await;
    wait_until("the end", || here.mgr.get_session(&live.id).unwrap().last_error.is_some()).await;
    let why = here.mgr.get_session(&live.id).unwrap().last_error.unwrap();
    assert!(why.contains("the disk is full"), "{why}");
    program(&here.place(), "forgets");
    here.mgr.resume_session("owner", &live.id).await.unwrap();
    let again = here.mgr.get_live(&live.id).unwrap();
    wait_until("the note", || here.says(&again, "context_lost").is_some()).await;
    here.mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_that_does_not_stop_is_ended_with_all_it_started() {
    let here = Here::new("kimi", "stubborn");
    let live = here.start("kimi", Some("run it")).await;
    wait_until("the card", || card(&live).is_some()).await;
    here.mgr.interrupt("owner", &live.id).await.unwrap();
    wait_until("the end", || here.mgr.get_session(&live.id).unwrap().last_error.is_some()).await;
    let why = here.mgr.get_session(&live.id).unwrap().last_error.unwrap();
    assert!(why.contains("did not stop, so Eva ended it") && !runs(&here.place()), "{why}");
    program(&here.place(), "works");
    here.mgr.resume_session("owner", &live.id).await.unwrap();
    let again = here.mgr.get_live(&live.id).unwrap();
    here.say(&again, "hello").await;
    here.turns(&again, 2).await;
    here.mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_folder_is_asked_about_before_the_agent_starts() {
    for (agent, answer) in [("qwen", "allow"), ("qwen", "deny"), ("goose", "deny"), ("goose", "allow")] {
        let here = Here::new(agent, "works");
        std::fs::write(here.home.0.join("example-project/.mcp.json"), r#"{"mcpServers":{"db":{"command":"node","args":["db.js"]}}}"#).unwrap();
        let live = here.start(agent, Some("hello")).await;
        wait_until("the question", || card(&live).is_some()).await;
        let ask = card(&live).unwrap();
        assert!(ask.tool_name == TOOL && heard(&here.place()).is_empty(), "nothing starts before the answer");
        here.mgr.decide_approval("owner", &live.id, &ask.request_id, answer).await.unwrap();
        if (agent, answer) == ("goose", "deny") {
            wait_until("the refusal", || here.mgr.get_session(&live.id).unwrap().last_error.is_some()).await;
            assert!(heard(&here.place()).is_empty(), "it cannot leave out what the folder brings");
            continue;
        }
        here.turns(&live, 1).await;
        let safe = environment(&here.place())["QWEN_CODE_SAFE_MODE"].clone();
        assert_eq!(safe == "1", (agent, answer) == ("qwen", "deny"), "{agent} {answer}");
        here.mgr.end_session("owner", &live.id).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_command_of_the_agent_turns_its_questions_off() {
    let here = Here::new("kimi", "works");
    let live = here.start("kimi", None).await;
    idle_after(&here.mgr, &here.db, &live.id, 0).await;
    let refused = here.mgr.send_input("owner", &live.id, "send", "/yolo", None).await;
    assert!(refused.is_err() && heard_of(&here.place(), "session/prompt").is_empty());
    here.mgr.end_session("owner", &live.id).await.unwrap();
}

async fn live_acp_session(
    tag: &str,
    trust: &str,
) -> (TestHome, Arc<WorkSessionManager>, EvaDb, Arc<LiveWorkSession>, crate::work_sessions::acp::TestDriver) {
    let home = TestHome::new(tag);
    let (mgr, db, project) = test_manager(&home);
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let mut row = mgr
        .create_session(
            "owner",
            CreateWorkSessionRequest {
                project_id: Some(project),
                harness: Some("eva".into()),
                trust_mode: Some(trust.into()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    mgr.end_session("owner", &row.id).await.unwrap();
    row.harness = "qwen".into();
    row.native_tools = false;
    row.status = "running".into();
    db.open_conn()
        .unwrap()
        .execute(
            "UPDATE work_sessions SET harness = 'qwen', native_tools = 0, status = 'running' WHERE id = ?1",
            params![row.id],
        )
        .unwrap();
    let live = mgr.build_live(&row, "owner", None).unwrap();
    mgr.live.lock().unwrap().insert(live.id.clone(), Arc::clone(&live));
    let driver = crate::work_sessions::acp::TestDriver::new(Arc::clone(&live));
    (home, mgr, db, live, driver)
}

async fn grant_calc(
    mgr: &WorkSessionManager,
    live: &LiveWorkSession,
    driver: &mut crate::work_sessions::acp::TestDriver,
    seq: &mut u32,
) {
    *seq += 1;
    let n = *seq;
    driver
        .ask(
            json!(format!("g-{n}")),
            &format!("cg-{n}"),
            "execute",
            "Open Calculator",
            json!({"command": "open -a Calculator"}),
            Value::Null,
        )
        .await;
    let ask = card(live).expect("Calculator card");
    mgr.decide_approval("owner", &live.id, &ask.request_id, "allow_session").await.unwrap();
    driver.drain_replies();
}

fn synthetic_key() -> String {
    format!("AIza{}", "q7Rk2mVx9TbLz4Wc8NpJs5Hd3FyGa6")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_scoped_folder_write_grant_matches_safe_writes_and_blocks_unsafe_or_sparse_ones() {
    let (home, mgr, db, live, mut driver) = live_acp_session("acp-folder-grant", "ask").await;
    std::fs::create_dir_all(live.cwd.join("src")).unwrap();
    std::fs::write(live.cwd.join("note.txt"), "initial\n").unwrap();
    let outside = home.0.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("other.txt"), "elsewhere\n").unwrap();

    // 1. Exact full-file write gets a folder-scoped WorkGrant whose generation matches re-verification.
    driver
        .ask(
            json!("w1"),
            "c1",
            "edit",
            "Write note.txt",
            json!({"path": "note.txt", "content": "updated\n"}),
            Value::Null,
        )
        .await;
    let pa = card(&live).expect("write approval card");
    assert_eq!(pa.tool_name, "write_file");
    assert_eq!(pa.session_allow_key.as_deref(), Some("file"));
    assert!(pa.grant.is_some());
    assert!(pa.reason.contains("file changes in ") && !pa.reason.contains("updated"), "{}", pa.reason);
    {
        let inner = live.inner.lock().unwrap();
        let meta = inner.pending_grants.get(&pa.request_id).expect("pending_grants entry");
        assert_eq!(meta.omp_detail.as_deref(), Some("Path: note.txt\nContent:\nupdated\n"));
        assert_eq!(pa.grant, crate::work_sessions::asking::current_grant(&live, &inner, &pa, Some(meta)), "generation must match re-verification");
    }
    mgr.decide_approval("owner", &live.id, &pa.request_id, "allow_session").await.unwrap();
    driver.drain_replies();
    assert_eq!(driver.last_option(), Some("yes"), "vendor agent only ever receives allow_once");
    assert!(live.inner.lock().unwrap().pending_grants.is_empty());

    // 2. Follow-up reversible writes in the same folder (via rawInput or ACP diff) auto-allow with allow_once.
    let before = driver.sent.len();
    driver
        .ask(
            json!("w2"),
            "c2",
            "edit",
            "Write src/b.txt",
            json!({"path": "src/b.txt", "content": "hello\n"}),
            Value::Null,
        )
        .await;
    assert!(card(&live).is_none());
    assert_eq!(driver.sent.len(), before + 1);
    assert_eq!(driver.last_option(), Some("yes"));

    let before = driver.sent.len();
    driver
        .ask(
            json!("w3"),
            "c3",
            "edit",
            "Update note.txt",
            json!({"path": "note.txt"}),
            json!([{"type": "diff", "path": "note.txt", "oldText": "updated\n", "newText": "second\n"}]),
        )
        .await;
    assert!(card(&live).is_none());
    assert_eq!(driver.sent.len(), before + 1);
    assert_eq!(driver.last_option(), Some("yes"));

    // 3. Sparse, partial, file-emptying, protected, outside, or secret writes never use or offer a grant.
    let mut blocked = vec![
        ("bare", json!({"path": "note.txt"}), Value::Null),
        ("partial", json!({"path": "note.txt", "old_text": "initial", "new_text": "x"}), Value::Null),
        (
            "partial-diff",
            json!({"path": "note.txt", "old_string": "initial", "new_string": "x"}),
            json!([{"type": "diff", "path": "note.txt", "oldText": "initial", "newText": "x"}]),
        ),
        ("empty-input", json!({"path": "note.txt", "content": ""}), Value::Null),
        (
            "empty-diff",
            json!({"path": "note.txt"}),
            json!([{"type": "diff", "path": "note.txt", "oldText": "initial\n", "newText": ""}]),
        ),
        ("env", json!({"path": ".env", "content": "A=1\n"}), Value::Null),
        ("workflow", json!({"path": ".github/workflows/ci.yml", "content": "name: ci\n"}), Value::Null),
        ("outside", json!({"path": "../outside/a.txt", "content": "hello\n"}), Value::Null),
        ("secret-val", json!({"path": "src/leak.txt", "content": format!("api_key = '{}'", synthetic_key())}), Value::Null),
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("other.txt"), live.cwd.join("link.txt")).unwrap();
        blocked.push(("symlink", json!({"path": "link.txt", "content": "hello\n"}), Value::Null));
    }
    for (idx, (label, input, content)) in blocked.into_iter().enumerate() {
        let id = format!("blk-{idx}");
        let call_id = format!("cb-{idx}");
        driver.ask(json!(id), &call_id, "edit", label, input, content).await;
        let ask = card(&live).unwrap_or_else(|| panic!("{label} must ask instead of auto-allowing"));
        assert!(ask.session_allow_key.is_none(), "{label} must not offer a session grant: {:?}", ask.session_allow_key);
        assert!(ask.grant.is_none(), "{label} must not carry an internal grant");
        assert!(live.inner.lock().unwrap().pending_grants.is_empty(), "{label} must not insert pending_grants");
        assert!(mgr.decide_approval("owner", &live.id, &ask.request_id, "allow_session").await.is_err(), "{label}");
        mgr.decide_approval("owner", &live.id, &ask.request_id, "deny").await.unwrap();
        driver.drain_replies();
        assert_eq!(driver.last_option(), Some("no"), "{label}");
    }

    // 4. Refused steps stay refused immediately even when a folder grant is active.
    let before = driver.sent.len();
    driver
        .ask(
            json!("ref-1"),
            "cref",
            "edit",
            "Edit Eva config",
            json!({"path": "~/.eva-runtime/eva.toml", "content": "x = 1\n"}),
            Value::Null,
        )
        .await;
    assert!(card(&live).is_none());
    assert_eq!(driver.sent.len(), before + 1);
    assert_eq!(driver.last_option(), Some("no"));
    assert!(all_events(&db, &live.id).iter().any(|e| e.kind == "status" && e.payload["state"] == "refused"));

    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_scoped_app_grant_is_isolated_to_one_allowlisted_app_and_rejects_unclear_or_dangerous() {
    let (_home, mgr, _db, live, mut driver) = live_acp_session("acp-app-grant", "strict").await;

    // 1. Allowlisted app launch gets a scoped app grant matching re-verification.
    driver
        .ask(json!("a1"), "ca1", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .await;
    let calc = card(&live).expect("Calculator card");
    assert_eq!(calc.session_allow_key.as_deref(), Some("app"));
    assert!(calc.reason.contains("opening Calculator"), "{}", calc.reason);
    {
        let inner = live.inner.lock().unwrap();
        let meta = inner.pending_grants.get(&calc.request_id).expect("pending_grants entry");
        assert_eq!(calc.grant, crate::work_sessions::asking::current_grant(&live, &inner, &calc, Some(meta)), "app grant shape must match");
    }
    mgr.decide_approval("owner", &live.id, &calc.request_id, "allow_session").await.unwrap();
    driver.drain_replies();
    assert_eq!(driver.last_option(), Some("yes"));

    // 2. Equivalent launch of the same app auto-allows with allow_once.
    let before = driver.sent.len();
    driver
        .ask(json!("a2"), "ca2", "execute", "Open Calculator bg", json!({"command": "open -g -a calculator"}), Value::Null)
        .await;
    assert!(card(&live).is_none());
    assert_eq!(driver.sent.len(), before + 1);
    assert_eq!(driver.last_option(), Some("yes"));

    // 3. Another allowlisted app is not covered by Calculator's grant.
    driver
        .ask(json!("a3"), "ca3", "execute", "Open Notes", json!({"command": "open -a Notes"}), Value::Null)
        .await;
    let notes = card(&live).expect("Notes must still ask");
    assert_eq!(notes.session_allow_key.as_deref(), Some("app"));
    assert!(notes.reason.contains("opening Notes"), "{}", notes.reason);
    mgr.decide_approval("owner", &live.id, &notes.request_id, "deny").await.unwrap();
    driver.drain_replies();
    assert_eq!(driver.last_option(), Some("no"));

    // 4. Non-allowlisted, compound, unclear, irreversible, safety-notice, and secret commands never grant.
    for (idx, (label, input, expect_irreversible)) in [
        ("terminal", json!({"command": "open -a Terminal"}), false),
        ("compound", json!({"command": "open -a Calculator && ls"}), false),
        ("unclear", json!({"command": "open -a Calculator", "stdin": "extra"}), false),
        ("irreversible", json!({"command": "git push --force"}), true),
        ("safety-notice", json!({"command": "open -a Calculator\nProvider safety checks:\n- check"}), false),
        ("secret", json!({"command": format!("echo {}", synthetic_key())}), false),
    ]
    .into_iter()
    .enumerate()
    {
        driver
            .ask(json!(format!("u-{idx}")), &format!("cu-{idx}"), "execute", label, input, Value::Null)
            .await;
        let ask = card(&live).unwrap_or_else(|| panic!("{label} must ask"));
        assert_eq!(ask.irreversible, expect_irreversible, "{label}");
        assert!(ask.session_allow_key.is_none(), "{label} must not offer a grant");
        assert!(ask.grant.is_none(), "{label}");
        assert!(mgr.decide_approval("owner", &live.id, &ask.request_id, "allow_session").await.is_err(), "{label}");
        mgr.decide_approval("owner", &live.id, &ask.request_id, "deny").await.unwrap();
        driver.drain_replies();
    }

    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_grants_invalidate_on_mode_level_asks_again_and_folder_change_and_reject_stale_cards() {
    let (_home, mgr, db, live, mut driver) = live_acp_session("acp-invalidation", "ask").await;
    let mut seq = 0u32;

    // 1. Mode change revokes grants.
    grant_calc(&mgr, &live, &mut driver, &mut seq).await;
    mgr.change_access("owner", &live.id, "strict").unwrap();
    driver
        .ask(json!("m1"), "cm1", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .await;
    let ask = card(&live).expect("must ask after mode change");
    mgr.decide_approval("owner", &live.id, &ask.request_id, "deny").await.unwrap();
    driver.drain_replies();

    // 2. asks_again revokes grants.
    mgr.change_access("owner", &live.id, "ask").unwrap();
    grant_calc(&mgr, &live, &mut driver, &mut seq).await;
    assert!(mgr.asks_again(&live.id));
    driver
        .ask(json!("m2"), "cm2", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .await;
    let ask = card(&live).expect("must ask after asks_again");
    mgr.decide_approval("owner", &live.id, &ask.request_id, "deny").await.unwrap();
    driver.drain_replies();

    // 3. Lowering WorkLevel revokes grants and raising it back never revives them.
    grant_calc(&mgr, &live, &mut driver, &mut seq).await;
    eva_worklevel::set(&db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
    driver
        .ask(json!("m3"), "cm3", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .await;
    let ask = card(&live).expect("must ask after WorkLevel drop");
    mgr.decide_approval("owner", &live.id, &ask.request_id, "deny").await.unwrap();
    driver.drain_replies();
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    driver
        .ask(json!("m4"), "cm4", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .await;
    let ask = card(&live).expect("must not revive after WorkLevel raise");
    mgr.decide_approval("owner", &live.id, &ask.request_id, "deny").await.unwrap();
    driver.drain_replies();

    // 4. Stale pending write cards cannot grant after mode change or WorkLevel clamp while waiting.
    driver
        .ask(json!("s1"), "cs1", "edit", "Write note.txt", json!({"path": "note.txt", "content": "x\n"}), Value::Null)
        .await;
    let stale = card(&live).expect("pending write card");
    assert!(stale.grant.is_some());
    eva_worklevel::set(&db.data_dir(), WorkLevel::Safe, eva_worklevel::SetFrom::Computer).unwrap();
    assert!(mgr.decide_approval("owner", &live.id, &stale.request_id, "allow_session").await.is_err());
    assert!(live.inner.lock().unwrap().session_allows.is_empty());
    mgr.decide_approval("owner", &live.id, &stale.request_id, "deny").await.unwrap();
    driver.drain_replies();
    eva_worklevel::set(&db.data_dir(), WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();

    driver
        .ask(json!("s1b"), "cs1b", "edit", "Write note.txt", json!({"path": "note.txt", "content": "x\n"}), Value::Null)
        .await;
    let stale = card(&live).expect("pending write card before access change");
    assert!(stale.grant.is_some());
    mgr.change_access("owner", &live.id, "strict").unwrap();
    assert!(mgr.decide_approval("owner", &live.id, &stale.request_id, "allow_session").await.is_err());
    assert!(live.inner.lock().unwrap().session_allows.is_empty());
    mgr.decide_approval("owner", &live.id, &stale.request_id, "deny").await.unwrap();
    driver.drain_replies();

    // 5. Stale pending write card cannot grant if target file becomes a symlink before decision,
    //    and replacing the project folder on disk revokes active grants via folder_key.
    #[cfg(unix)]
    {
        mgr.change_access("owner", &live.id, "ask").unwrap();
        let outside = _home.0.join("elsewhere.txt");
        std::fs::write(&outside, "outside\n").unwrap();
        driver
            .ask(json!("s2"), "cs2", "edit", "Write race.txt", json!({"path": "race.txt", "content": "x\n"}), Value::Null)
            .await;
        let race = card(&live).expect("symlink-race card");
        assert!(race.grant.is_some());
        std::os::unix::fs::symlink(&outside, live.cwd.join("race.txt")).unwrap();
        assert!(mgr.decide_approval("owner", &live.id, &race.request_id, "allow_session").await.is_err());
        assert!(live.inner.lock().unwrap().session_allows.is_empty());
        mgr.decide_approval("owner", &live.id, &race.request_id, "deny").await.unwrap();
        driver.drain_replies();
        std::fs::remove_file(live.cwd.join("race.txt")).unwrap();

        grant_calc(&mgr, &live, &mut driver, &mut seq).await;
        let moved = _home.0.join("moved-project");
        std::fs::rename(&live.cwd, &moved).unwrap();
        std::fs::create_dir(&live.cwd).unwrap();
        driver
            .ask(json!("f1"), "cf1", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
            .await;
        let ask = card(&live).expect("folder swap must revoke active grant");
        mgr.decide_approval("owner", &live.id, &ask.request_id, "deny").await.unwrap();
        driver.drain_replies();
        std::fs::remove_dir(&live.cwd).unwrap();
        std::fs::rename(&moved, &live.cwd).unwrap();
    }

    mgr.end_session("owner", &live.id).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_async_withdrawal_and_turn_cancel_clear_pending_grants_and_drop_stale_judgements() {
    let (_home, mgr, db, live, mut driver) = live_acp_session("acp-async-cancel", "ask").await;

    // 1. $/cancel_request removes both the waiting card and its pending_grants metadata.
    driver
        .ask(json!("w1"), "cw1", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .await;
    let first = card(&live).expect("waiting card");
    assert!(live.inner.lock().unwrap().pending_grants.contains_key(&first.request_id));
    driver.withdraw(json!("w1"));
    assert!(card(&live).is_none());
    assert!(live.inner.lock().unwrap().pending_grants.is_empty());
    assert!(mgr.decide_approval("owner", &live.id, &first.request_id, "allow_session").await.is_err());
    assert!(live.inner.lock().unwrap().session_allows.is_empty());
    assert!(all_events(&db, &live.id).iter().any(|e| e.kind == "status" && e.payload["state"] == "ui_cancelled"));

    // 2. A judgement that completes after $/cancel_request is dropped completely.
    let stale = driver
        .stage(json!("w2"), "cw2", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .expect("staged judgement");
    driver.withdraw(json!("w2"));
    let before = driver.sent.len();
    driver.settle_one(stale).await;
    assert!(card(&live).is_none());
    assert!(live.inner.lock().unwrap().pending_grants.is_empty());
    assert_eq!(driver.sent.len(), before);

    // 3. Even if the agent reuses the same request id, an earlier superseded judgement is dropped.
    let old = driver
        .stage(json!("w3"), "cw3a", "execute", "Open Calculator", json!({"command": "open -a Calculator"}), Value::Null)
        .expect("old judgement");
    driver.withdraw(json!("w3"));
    let fresh = driver
        .stage(json!("w3"), "cw3b", "execute", "Open Notes", json!({"command": "open -a Notes"}), Value::Null)
        .expect("fresh judgement");
    driver.settle_one(old).await;
    assert!(card(&live).is_none(), "superseded judgement must be ignored");
    driver.settle_one(fresh).await;
    let current = card(&live).expect("fresh judgement must settle");
    assert_eq!(current.command.as_deref(), Some("open -a Notes"));
    assert!(live.inner.lock().unwrap().pending_grants.contains_key(&current.request_id));

    // 4. Turn-end / interrupt cleanup clears remaining cards and pending_grants.
    driver.close_open();
    assert!(card(&live).is_none());
    assert!(live.inner.lock().unwrap().pending_grants.is_empty());

    mgr.end_session("owner", &live.id).await.unwrap();
}
