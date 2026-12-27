//! With `shell_line` a Work session asks, shows and saves the same as without it.
use super::*;
use crate::harness_chat::tests::shell_line::{call, stands_for, with_tuning, ALLOWED, REFUSED};
use crate::harness_chat::tests::{spawn_scripted_openai, sse_text, sse_tool_call};

/// Every event and saved message of a session with one turn for each line.
async fn work(shell_line: bool, access: &str) -> Vec<Value> {
    let home = TestHome::new("shell-line");
    let (_, db, project_id) = native_manager(&home);
    std::fs::write(home.0.join("example-project/README.md"), "A demo.\n").unwrap();
    eva_worklevel::set(&db.data_dir(), eva_worklevel::WorkLevel::Balanced, eva_worklevel::SetFrom::Computer).unwrap();
    let lines: Vec<(&str, &str)> =
        ALLOWED.iter().map(|line| (*line, "allow")).chain(REFUSED.iter().map(|line| (*line, "deny"))).collect();
    let mut tuning: &[&str] = &[];
    let replies = lines.iter().enumerate().flat_map(|(n, (line, _))| {
        let (needs, name, arguments) = call(shell_line, line, &json!({ "timeout_secs": 20 }));
        tuning = needs;
        [sse_tool_call(&format!("c{n}"), name, &arguments), sse_text("Done.")]
    });
    let (url, requests) = spawn_scripted_openai(replies.collect());
    let lane = format!("[[lanes]]\nid = \"desk\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"demo-model\"\n");
    let cfg = with_tuning(tuning, toml::from_str(&lane).unwrap());
    let mgr = Arc::new(WorkSessionManager::new(Arc::new(cfg), db.clone()));
    let request = CreateWorkSessionRequest { trust_mode: Some(access.into()), ..native_request(&project_id) };
    let sid = mgr.create_session("owner", request).await.unwrap().id;
    let live = mgr.get_live(&sid).unwrap();
    for (n, (line, answer)) in lines.iter().enumerate() {
        mgr.send_input("owner", &sid, "send", "Go on", None).await.unwrap();
        let goes_alone = access == "smart" && {
            let step = eva_approvals::judge_call("run_command", &stands_for(line), &live.cwd);
            eva_approvals::decide(eva_approvals::Mode::Smart, &step) == eva_approvals::Verdict::Run
        };
        if !goes_alone {
            wait_until("the question", || !live.snapshot_details().0.is_empty()).await;
            let pending = live.snapshot_details().0.pop().unwrap();
            assert_eq!(pending.tool_name, "run_command");
            assert_eq!(pending.command.unwrap(), crate::work_policy::command_line(&stands_for(line)));
            assert!(pending.summary.ends_with(" for up to 20 seconds?"), "{}", pending.summary);
            mgr.decide_approval("owner", &sid, &pending.request_id, answer).await.unwrap();
        }
        wait_until("the turn", || {
            let ended = all_events(&db, &sid).iter().filter(|e| e.kind == "turn_end").count();
            ended > n && mgr.get_session(&sid).unwrap().status == "idle"
        })
        .await;
    }
    let mut seen: Vec<Value> = all_events(&db, &sid).into_iter().map(|e| json!([e.kind, e.payload])).collect();
    let saved = std::fs::read_to_string(db.data_dir().join("work-native").join(format!("{sid}.jsonl"))).unwrap();
    let records = saved.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
    seen.extend(records.filter(|record| record["record"] == "message").map(|record| record["message"].clone()));
    mgr.end_session("owner", &sid).await.unwrap();
    assert_eq!(json!(*requests.lock().unwrap()).to_string().contains("run_command"), !shell_line);
    // A temporary folder can be written in two ways, such as with a link or two slashes in it.
    let real = home.0.canonicalize().unwrap().display().to_string();
    let text = json!(seen).to_string().replace(&real, "/home/user").replace(&home.0.display().to_string(), "/home/user").replace(&sid, "SESSION");
    without_ids(serde_json::from_str(&text).unwrap())
}

/// Leaves out what differs between any two sessions.
fn without_ids(mut seen: Vec<Value>) -> Vec<Value> {
    fn clean(value: &mut Value) {
        match value {
            Value::Object(fields) => {
                fields.retain(|name, _| !["request_id", "created_at", "duration_ms", "ms", "message_id", "id", "ts", "pid"].contains(&name.as_str()));
                fields.values_mut().for_each(clean);
            }
            Value::Array(values) => values.iter_mut().for_each(clean),
            _ => {}
        }
    }
    seen.iter_mut().for_each(clean);
    seen
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_asks_shows_and_saves_a_line_as_the_command_it_stands_for() {
    for access in ["strict", "smart"] {
        let (new, old) = (work(true, access).await, work(false, access).await);
        for (new, old) in new.iter().zip(&old) {
            assert_eq!(new, old, "{access}");
        }
        assert_eq!(new.len(), old.len());
    }
}
