use super::test_kit::*;
use super::*;
use eva_machines::other_eva::work::Work;

mod before;
pub(super) mod kit;
#[cfg(windows)]
mod windows;

#[tokio::test]
async fn work_is_written_down_there_and_comes_only_through_the_command() {
    let ask = json!({"do": "session_interrupt", "id": "ws_1"});
    let web = page(Arc::new(Fake::default()), false).await;
    assert_eq!(web.call("POST", "/api/local/other-eva", ask.clone()).await.1, json!({"no": "only_by_command"}));
    assert!(!web.audit().contains("other_eva_work"));

    let socket = page(Arc::new(Fake::default()), true).await;
    assert_eq!(socket.call("POST", "/api/local/other-eva", ask).await.1, json!({"no": "gone"}));
    assert!(socket.audit().contains("another-eva other_eva_work do=session_interrupt session=ws_1 result=not done"));
    let read = json!({"do": "session_read", "id": "ws_1", "after": 0, "wait": 0});
    assert_eq!(socket.call("POST", "/api/local/other-eva", read).await.1, json!({"no": "gone"}));
    assert_eq!(socket.audit().matches("other_eva_work").count(), 1, "a question changes nothing");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_false_or_malformed_free_work_flag_never_enables_free_work() {
    let there = kit::there(vec![]);
    let ask = |flag| answer::received(there.st.clone(),
        json!({"do":"run_ask", "command":"mkdir demo", "freely":flag, "whole":true}), true);
    assert_eq!(ask(json!(true)).await["no"], "asks_first");
    free::tests::allow_others(&there.st.db, eva_approvals::Boxes { in_my_name:false, deletes:false });
    for flag in [json!(false), json!("yes"), json!(null)] {
        assert_eq!(ask(flag).await["answer"]["state"], "asks");
    }
    assert_eq!(ask(json!(true)).await["answer"]["state"], "free");
}

#[test]
fn every_kind_of_work_is_told_apart_from_the_older_requests() {
    for verb in Work::VERBS {
        let read = Asked::read(json!({"do": verb, "stranger": true}));
        assert_eq!(read.err(), Some(json!({"no": "unreadable"})), "{verb}");
    }
}

/// As in a chat: what the owner does at this computer goes on freely there, and what comes from a
/// phone or another program does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_starts_free_work_only_for_the_owner_at_this_computer() {
    let hello = crate::harness_chat::tests::sse_text("Hello.");
    let there = kit::there(vec![hello; 4]);
    let way = there.way();
    let (_dir, st) = eva();
    connect(&st, way.clone());
    machines(&st.db.data_dir()).set_eva_seen(BOX, true).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = router(st.clone(), false).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let start = |n: u8, more: Option<(&'static str, &'static str)>| {
        let (url, origin, ask) = (format!("{base}/api/local/other-evas/gpu-box/work"), base.clone(), json!(there.start(n, "Say hello.")));
        async move {
            tokio::task::spawn_blocking(move || {
                let page = ureq::post(&url).set("Origin", &origin).set("Sec-Fetch-Site", "same-origin").set("X-Eva-Agent", "active");
                more.iter().fold(page, |page, (name, value)| page.set(name, value)).send_json(ask).unwrap();
            })
            .await
            .unwrap();
        }
    };
    let freely = || way.sent("session_start").pop().unwrap()["freely"] == true;
    free::tests::allow_others(&there.st.db, Default::default());
    start(1, None).await;
    assert!(!freely(), "only the other computer allowed it");
    free::tests::allow_here(&st.db, BOX, Default::default());
    Computers::of(&st.db).ask(&machines(&st.db.data_dir()).list()[0], false).await;
    start(2, None).await;
    assert!(freely());
    start(3, Some(("X-Eva-Client", "ios"))).await;
    assert!(!freely(), "a phone");
    start(4, Some(("X-Forwarded-For", "192.0.2.10"))).await;
    assert!(!freely(), "a page that was opened from somewhere else");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_started_from_the_page_is_there_when_the_page_opens_again() {
    let there = kit::there(vec![crate::harness_chat::tests::sse_text("Hello.")]);
    let web = page(there.way(), false).await;
    assert_eq!(web.call("POST", "/api/local/other-evas/gpu-box", json!({})).await.0, 200);
    let sessions = || async { web.call("GET", "/api/local/other-evas", Value::Null).await.1["computers"][0]["overview"]["sessions"].as_array().unwrap().len() };
    assert_eq!(sessions().await, 0);
    let started = web.call("POST", "/api/local/other-evas/gpu-box/work", json!(there.start(1, "Say hello."))).await;
    assert_eq!(started.0, 200, "{started:?}");
    // The page did not ask for it again.
    for _ in 0..200 {
        if sessions().await == 1 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the new session is not on the page");
}

/// From one web page to a different Eva and back, including every check on a proposed change.
#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn the_page_chooses_a_remote_project_and_only_its_named_approval_writes_there() {
    use crate::harness_chat::tests::{sse_text, sse_tool_call};
    const WORK: &str = "/api/local/other-evas/gpu-box/work";
    let write = |id, file| sse_tool_call(id, "write_file", &json!({"path":file,"content":"One line."}).to_string());
    let there = kit::there(vec![
        write("one", "first.txt"), sse_text("Stopped."),
        write("two", "second.txt"), sse_text("Written."),
    ]);
    crate::approvals_exec::init_schema(&there.st.db).unwrap();
    let way = there.way();
    let web = page(way.clone(), false).await;
    assert_eq!(web.call("POST", "/api/local/other-evas/gpu-box", json!({})).await.0, 200);
    let (status, choices) = web.call("POST", WORK, json!({"do":"chat_places","agent":"eva"})).await;
    assert_eq!(status, 200, "{choices}");
    let project = &choices["places"][0];
    assert_eq!(project["id"], there.project);
    assert_eq!(project["name"], "demo-repo");
    assert_eq!(project["changes"], true);
    let (status, menu) = web.call("POST", WORK, json!({"do":"model_menu","agent":"eva"})).await;
    assert_eq!(status, 200, "{menu}");
    assert!(!menu.to_string().contains("http://"));
    let account = menu["accounts"].as_array().unwrap().iter().find(|a| a["name"] == "This computer").unwrap();
    let key = account["models"][0]["id"].as_str().unwrap();
    for (number, file, answer) in [(1, "first.txt", "deny"), (2, "second.txt", "allow")] {
        let mut start = json!({"do":"chat_say","agent":"eva","ticket":kit::ticket(number),"id":null,
            "text":"Make a note","project":project["id"]});
        if number == 2 { start["model"] = json!({"key":key}); }
        let (status, opened) = web.call("POST", WORK, start).await;
        assert_eq!(status, 200, "{opened}");
        let session = opened["session"].as_str().unwrap();
        let path = there.home.join("demo-repo").join(file);
        let read = |after| web.call("POST", WORK, json!({"do":"chat_read","agent":"eva","id":session,"after":after,"wait":2}));
        let mut after = 0;
        let mut decided = false;
        let mut done = false;
        for _ in 0..15 {
            let (status, news) = read(after).await;
            assert_eq!(status, 200, "{news}");
            after = news["number"].as_u64().unwrap();
            if news["state"] == "needs_you" && !decided {
                let step = &news["waiting"][0];
                assert_eq!(step["approval"], true);
                assert!(step["folder"].as_str().unwrap().ends_with("demo-repo"), "{step}");
                assert!(step.to_string().contains(file) && step["text"].as_str().unwrap().contains("One line."));
                assert!(!path.exists());
                let decision = json!({"do":"chat_answer","agent":"eva","id":session,"request":step["request"],"answer":answer});
                let (status, reply) = web.call("POST", WORK, decision).await;
                if status != 200 {
                    // Settle a pending turn even when the page fails to submit its answer.
                    let _ = web.call("POST", WORK, json!({"do":"chat_stop","agent":"eva","id":session})).await;
                }
                assert_eq!(status, 200, "{reply}");
                decided = true;
            }
            if news["state"] == "idle" && decided {
                done = true;
                break;
            }
        }
        assert!(done && decided);
        assert!(!web.st.db.data_dir().join(file).exists());
        assert!(!there.home.join(file).exists());
        if answer == "allow" {
            assert_eq!(std::fs::read_to_string(path).unwrap(), "One line.");
        } else {
            assert!(!path.exists());
        }
    }
    assert_eq!(way.beside.requests.lock().unwrap().iter().filter(|body| body.contains("chat_answer")).count(), 2);
}
