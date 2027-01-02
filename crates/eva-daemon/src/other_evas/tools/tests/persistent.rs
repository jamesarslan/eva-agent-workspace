//! A Work session of Eva Native whose work is on another computer: a yes that comes late, a No, what
//! counts as a check there, and waiting for an agent that works there.
use super::*;
use crate::work_sessions::{CreateWorkSessionRequest, PendingApproval};

/// This Eva with a session of the owner, and the other one beside it.
struct Pair {
    own: There,
    there: There,
    way: Arc<Way>,
    sid: String,
}

fn list(status: &str) -> String {
    sse_tool_call("l", "update_todo", &json!({"items": [{"id": "1", "title": "Do it there", "status": status}]}).to_string())
}

fn step(more: Value) -> String {
    sse_tool_call("s", WORK, &more.to_string())
}

fn read() -> String {
    sse_tool_call("r", LOOK, &json!({"computer": "gpu-box", "what": "read"}).to_string())
}

/// The model here gives `replies`. With `persistent` the first message is a goal.
async fn pair(there: There, replies: Vec<String>, persistent: bool) -> Pair {
    let own = crate::other_evas::work_tests::kit::there(replies);
    let way = there.way();
    connect(&own.st, way.clone());
    machines(&own.st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    let mut request = json!({"project_id": own.project, "harness": "eva", "trust_mode": "smart", "preset": "lane:desk", "native_tools": true, "prompt": "Do it there"});
    if persistent {
        request["persistent"] = json!({});
    }
    let request: CreateWorkSessionRequest = serde_json::from_value(request).unwrap();
    let sid = own.sessions().create_session("local-owner", request).await.unwrap().id;
    Pair { own, there, way, sid }
}

impl Pair {
    fn cards(&self) -> Vec<PendingApproval> {
        self.own.sessions().get_live(&self.sid).unwrap().snapshot_details().0
    }

    fn goal(&self) -> Value {
        self.own.sessions().goal_shown(&self.sid).unwrap()
    }

    fn events(&self) -> Vec<Value> {
        self.own.sessions().list_events(&self.sid, 0, 1000).unwrap().into_iter().map(|e| json!({"kind": e.kind, "payload": e.payload})).collect()
    }

    fn questions(&self) -> usize {
        self.events().iter().filter(|e| e["kind"] == "approval_request").count()
    }

    fn asked(&self) -> usize {
        self.own.asked.lock().unwrap().len()
    }

    /// What the program or the last step told the model with request `n`.
    fn told(&self, n: usize) -> String {
        self.own.asked.lock().unwrap()[n]["messages"].as_array().unwrap().last().unwrap()["content"].to_string()
    }

    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        for _ in 0..800 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        self.did_not_come(what).await
    }

    /// The question stood until the goal went on without an answer, and only then somebody answers.
    async fn late(&self, says: &str) {
        self.until("the open question", || self.goal()["note"] == "It waits for your answer." && self.cards().len() == 1).await;
        let id = self.cards()[0].request_id.clone();
        self.own.sessions().decide_approval("local-owner", &self.sid, &id, says).await.unwrap();
    }

    /// Sessions that still ask something would hold the failing test back.
    async fn did_not_come(&self, what: &str) {
        let seen = format!("{} {:#?}", self.goal(), self.events());
        self.end().await;
        panic!("{what} did not come: {seen}");
    }

    async fn end(&self) {
        self.own.sessions().end_session("local-owner", &self.sid).await.unwrap();
        // An agent there that still waits for a yes would hold this test back.
        for (id, _, status, _) in self.there.sessions().live_states() {
            if status != "ended" {
                self.there.sessions().end_session("owner", &id).await.unwrap();
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_command_there_counts_once() {
    let there = there(Vec::new());
    let made = there.home.join("made");
    let call = step(on_the_box("run", json!({"command": format!("mkdir {}", made.display())})));
    let pair = pair(there, vec![list("in_progress"), call.clone(), sse_text("I wait."), call.clone(), call], true).await;
    pair.late("allow").await;
    pair.until("the folder", || made.is_dir()).await;
    // The same step once more has a question of its own.
    pair.until("the next question", || pair.cards().len() == 1).await;
    assert_eq!((pair.questions(), pair.way.sent("run").len()), (2, 1));
    pair.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_a_command_with_a_key_does_not_ask_in_a_circle() {
    let there = there(Vec::new());
    let made = there.home.join("made");
    let key = ["ghp_", "Zx8Kq2Lm9Pv4", "Rt7Wn3Bc6Yd1", "Hs5Jf0Gu2Ea8"].concat();
    let export = if cfg!(windows) { "$env:K=" } else { "export K=" };
    let call = step(on_the_box("run", json!({"command": format!("{export}'{key}'; mkdir {}", made.display())})));
    let wait = || sse_text("I wait.");
    let pair = pair(there, vec![list("in_progress"), call.clone(), wait(), call.clone(), wait(), call.clone(), wait(), call.clone(), wait()], true).await;
    pair.late("allow").await;
    pair.until("the question of the other computer", || pair.questions() == 2).await;
    assert!(!made.exists());
    pair.late("allow").await;
    pair.until("the folder", || made.is_dir()).await;
    // Both yeses are used up.
    pair.until("the next question", || pair.questions() == 3).await;
    assert_eq!(pair.way.sent("run").iter().filter(|ask| ask["yes"] == true).count(), 1);
    pair.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_late_yes_to_an_agent_there_starts_it_and_writes_to_it_once() {
    for what in ["start", "say"] {
        let there = there(vec![sse_text("Hello."), sse_text("Hello again.")]);
        let open = match what {
            "say" => there.started(1, "Say hello.").await.session,
            _ => String::new(),
        };
        let mut args = json!({"message": "Say hello again."});
        if !open.is_empty() {
            args["session"] = json!(open);
        }
        let call = step(on_the_box(what, args));
        let pair = pair(there, vec![list("in_progress"), call.clone(), sse_text("I wait."), call.clone(), call], true).await;
        pair.late("allow").await;
        pair.until("the next question", || pair.questions() == 2).await;
        assert_eq!(pair.way.sent(&format!("session_{what}")).len(), 1, "{what}");
        pair.end().await;
        for (id, ..) in pair.there.sessions().live_states() {
            pair.there.sessions().end_session("owner", &id).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_test_there_is_no_proof_and_one_that_passed_is_shown() {
    let command = if cfg!(windows) { "./check.cmd" } else { "sh check.sh" };
    let test = || step(on_the_box("run", json!({"command": command, "project": "demo-repo"})));
    let there = there(Vec::new());
    let project = there.home.join("demo-repo");
    if cfg!(windows) {
        std::fs::write(project.join("check.cmd"), "@echo off\r\necho Ran 1 test\r\nif not exist fixed (echo FAILED & exit /b 1)\r\necho OK\r\n").unwrap();
    } else {
        std::fs::write(project.join("check.sh"), "echo Ran 1 test\n[ -e fixed ] || { echo FAILED; exit 1; }\necho OK\n").unwrap();
    }
    let pair = pair(there, vec![list("in_progress"), test(), list("done"), sse_text("It works."), test(), list("done"), sse_text("It works.")], true).await;
    let allow = || async {
        pair.until("the question", || pair.cards().len() == 1).await;
        let id = pair.cards()[0].request_id.clone();
        pair.own.sessions().decide_approval("local-owner", &pair.sid, &id, "allow").await.unwrap();
    };
    allow().await;
    pair.until("the second test", || pair.asked() > 3 && pair.cards().len() == 1).await;
    let told = pair.told(3);
    assert!(told.contains(&format!("Not done yet: `{command} on gpu-box in demo-repo` failed and has not passed since.")), "{told}");
    let failed = pair.events().into_iter().find(|e| e["kind"] == "tool_end" && e["payload"].to_string().contains("code 1")).unwrap();
    assert_eq!(failed["payload"]["is_error"], true, "{failed}");
    std::fs::write(project.join("fixed"), "").unwrap();
    allow().await;
    pair.until("the end", || pair.goal()["state"] == "ended").await;
    let report = pair.goal()["report"].clone();
    assert_eq!(report["done"], json!([{"title": "Do it there", "proof": format!("{command} on gpu-box in demo-repo")}]), "{report}");
    pair.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn after_a_no_to_a_step_there_nothing_goes_on_by_itself() {
    let there = there(Vec::new());
    let made = there.home.join("made");
    let look = sse_tool_call("k", "run_command", r#"{"program":"mkdir","args":["one"]}"#);
    let call = step(on_the_box("run", json!({"command": format!("mkdir {}", made.display())})));
    let pair = pair(there, vec![list("in_progress"), look, call, sse_text("You said no.")], false).await;
    pair.until("the question", || pair.cards().len() == 1).await;
    let id = pair.cards()[0].request_id.clone();
    pair.own.sessions().decide_approval("local-owner", &pair.sid, &id, "deny").await.unwrap();
    pair.until("the end of the turn", || pair.events().iter().any(|e| e["kind"] == "turn_end")).await;
    assert!(pair.events().iter().all(|e| e["payload"]["state"] != "going_on"), "{:#?}", pair.events());
    assert_eq!((pair.asked(), made.exists()), (4, false));
    pair.end().await;
}

/// Let Eva look at the other computer now, as she does by herself every 20 seconds.
async fn look_until(pair: &Pair, what: &str, done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        late::tests::look_now(&pair.own.st.db).await;
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    pair.did_not_come(what).await
}

/// The agent there works until a question about its step is answered, which stands for any long work.
fn waits_there(last: &str) -> There {
    there(vec![sse_tool_call("c1", "run_command", r#"{"program":"mkdir","args":["../made"]}"#), sse_text(last)])
}

async fn answer_there(pair: &Pair, says: &str) {
    let sessions = pair.there.sessions();
    // The local goal can rest or pause before the other agent has asked its question.
    pair.until("the approval on the other computer", || !sessions.list_needs_you().is_empty()).await;
    let [request]: [_; 1] = sessions.list_needs_you().try_into().unwrap();
    assert_eq!(request.kind, "approval");
    sessions.decide_approval("owner", &request.session_id, &request.request_id, says).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_rests_while_an_agent_there_works_and_goes_on_with_its_news() {
    let start = step(on_the_box("start", json!({"message": "Make a folder next to this one."})));
    let replies = vec![
        list("in_progress"), start, sse_text("It works there."),
        // It asks once more, and that brings nothing new.
        sse_text("It still works."),
        read(), sse_text("It waits for you there."), sse_text("I wait too."),
        read(), list("done"), sse_text("It made the folder."),
    ];
    let pair = pair(waits_there("The folder is there."), replies, true).await;
    pair.until("the question", || pair.cards().len() == 1).await;
    let id = pair.cards()[0].request_id.clone();
    pair.own.sessions().decide_approval("local-owner", &pair.sid, &id, "allow").await.unwrap();

    pair.until("the rest", || pair.goal()["note"] == "It waits for the agent on gpu-box in demo-repo.").await;
    let asked = pair.asked();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((pair.asked(), pair.goal()["state"].as_str()), (asked, Some("running")), "no model is asked meanwhile");
    assert_eq!(pair.own.sessions().get_session(&pair.sid).unwrap().status, "running");
    assert_eq!(pair.own.sessions().left(&pair.sid).unwrap().next, "It waits for the agent on gpu-box in demo-repo.");

    // The agent there needs somebody: one round, and then the goal rests again and says for whom.
    look_until(&pair, "the news", || pair.asked() > asked).await;
    assert!(pair.told(asked).contains("The agent on gpu-box in demo-repo waits for somebody. Read it with look_on_computer what=read, session ws_"), "{}", pair.told(asked));
    pair.until("the second rest", || pair.goal()["note"] == "The agent on gpu-box in demo-repo waits for you. Answer it on its page under Computers.").await;
    let asked = pair.asked();
    late::tests::look_now(&pair.own.st.db).await;
    assert_eq!(pair.asked(), asked, "the same question is told once");

    answer_there(&pair, "allow").await;
    look_until(&pair, "the result", || pair.asked() > asked).await;
    let told = pair.told(asked);
    assert!(told.contains("The agent on gpu-box in demo-repo is done. Read it with") && !told.contains("The folder is there."), "{told}");
    pair.until("the end", || pair.goal()["state"] == "ended").await;
    let report = pair.goal()["report"].clone();
    assert!(report["done"][0]["proof"].as_str().is_some_and(|proof| proof.ends_with("on gpu-box")), "{report}");
    pair.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_no_to_a_step_there_is_a_no_for_the_goal() {
    let call = step(on_the_box("run", json!({"command": "git push"})));
    // The agent sends it twice, and nothing else.
    let replies = vec![list("in_progress"), call.clone(), call, sse_text("You said no."), sse_text("I leave it."), sse_text("I leave it.")];
    let pair = pair(there(Vec::new()), replies, true).await;
    pair.until("the question", || pair.cards().len() == 1).await;
    let id = pair.cards()[0].request_id.clone();
    pair.own.sessions().decide_approval("local-owner", &pair.sid, &id, "deny").await.unwrap();
    pair.until("the next round", || pair.asked() > 4).await;
    let told = pair.told(4);
    assert!(told.contains("Refused. Do not go around it") && told.contains("Command: git push"), "{told}");
    assert!(!told.contains("Tried, and did not work") && !told.contains("failed twice"), "{told}");
    pair.end().await;
}

/// Whatever ends the wait, the goal hears of it, and does not sleep until its time is over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_that_rests_hears_when_nothing_comes_from_there() {
    for what in ["gone", "removed", "a day"] {
        let start = step(on_the_box("start", json!({"message": "Make a folder next to this one."})));
        let pair = pair(waits_there("Done."), vec![list("in_progress"), start, sse_text("It works there."), sse_text("It still works.")], true).await;
        pair.until("the question", || pair.cards().len() == 1).await;
        let id = pair.cards()[0].request_id.clone();
        pair.own.sessions().decide_approval("local-owner", &pair.sid, &id, "allow").await.unwrap();
        pair.until("the rest", || pair.goal()["note"] == "It waits for the agent on gpu-box in demo-repo.").await;
        let asked = pair.asked();
        let there: Vec<String> = pair.there.sessions().live_states().into_iter().map(|(id, ..)| id).collect();
        let db = &pair.own.st.db;
        let news = match what {
            "gone" => {
                pair.there.sessions().end_session("owner", &there[0]).await.unwrap();
                pair.there.sessions().delete_session("owner", &there[0]).await.unwrap();
                "The session on gpu-box in demo-repo is gone."
            }
            "removed" => {
                machines(&db.data_dir()).remove(BOX).unwrap();
                "is no longer saved here"
            }
            _ => {
                db.open_conn().unwrap().execute("UPDATE sent_work SET sent_at=sent_at-90000", []).unwrap();
                "gave no result for a day"
            }
        };
        look_until(&pair, what, || pair.asked() > asked).await;
        assert!(pair.told(asked).contains(news), "{what}: {}", pair.told(asked));
        pair.until("the end", || pair.goal()["state"] == "ended").await;
        pair.end().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_goal_that_was_paused_is_not_woken_and_hears_the_result_afterwards() {
    let start = step(on_the_box("start", json!({"message": "Say hello."})));
    let pair = pair(waits_there("Done."), vec![list("in_progress"), start, sse_text("It works there."), sse_text("It still works.")], true).await;
    pair.until("the question", || pair.cards().len() == 1).await;
    let id = pair.cards()[0].request_id.clone();
    pair.own.sessions().decide_approval("local-owner", &pair.sid, &id, "allow").await.unwrap();
    pair.until("the rest", || pair.goal()["note"] == "It waits for the agent on gpu-box in demo-repo.").await;
    let press = |action: &str| {
        let (sessions, sid) = (Arc::clone(pair.own.sessions()), pair.sid.clone());
        let change = serde_json::from_value(json!({"action": action})).unwrap();
        async move { sessions.change_goal("local-owner", &sid, change).await.unwrap() }
    };
    press("pause").await;
    pair.until("the pause", || pair.own.sessions().get_session(&pair.sid).unwrap().status == "idle").await;
    let asked = pair.asked();
    answer_there(&pair, "allow").await;
    // Give the paused goal a real result to leave unread before resuming it.
    pair.until("the result there", || matches!(pair.there.sessions().live_states().as_slice(), [(_, _, state, _)] if state == "idle")).await;
    for _ in 0..5 {
        late::tests::look_now(&pair.own.st.db).await;
    }
    assert_eq!((pair.asked(), pair.goal()["state"].as_str()), (asked, Some("paused")));
    press("go_on").await;
    look_until(&pair, "the result", || (asked..pair.asked()).any(|n| pair.told(n).contains("The agent on gpu-box in demo-repo is done."))).await;
    pair.end().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_and_the_time_reach_a_goal_that_rests() {
    let start = step(on_the_box("start", json!({"message": "Say hello."})));
    let replies = vec![list("in_progress"), start, sse_text("It works there."), sse_text("It still works."), sse_text("I hear you."), sse_text("It still works.")];
    let pair = pair(waits_there("Done."), replies, true).await;
    pair.until("the question", || pair.cards().len() == 1).await;
    let id = pair.cards()[0].request_id.clone();
    pair.own.sessions().decide_approval("local-owner", &pair.sid, &id, "allow").await.unwrap();
    let rests = || pair.goal()["note"] == "It waits for the agent on gpu-box in demo-repo.";
    pair.until("the rest", rests).await;
    let asked = pair.asked();
    pair.own.sessions().send_input("local-owner", &pair.sid, "send", "Also greet me.", None).await.unwrap();
    pair.until("the message", || pair.asked() > asked && pair.told(asked).contains("Also greet me.")).await;
    pair.until("the second rest", rests).await;
    let asked = pair.asked();
    // A quarter of a second from now, and without another word to the model.
    let change = serde_json::from_value(json!({"action": "limits", "limits": {"hours": 0.00007}})).unwrap();
    pair.own.sessions().change_goal("local-owner", &pair.sid, change).await.unwrap();
    pair.until("the end", || pair.goal()["state"] == "ended").await;
    assert_eq!((pair.asked(), pair.goal()["report"]["reached"].as_bool()), (asked, Some(false)), "{}", pair.goal());
    pair.end().await;
}
