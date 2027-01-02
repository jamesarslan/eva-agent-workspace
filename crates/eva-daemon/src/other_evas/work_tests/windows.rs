//! Use the same pipe as the CLI and an isolated daemon state with a loopback model.
use super::kit::{there, ticket};
use crate::caller::Door;
use crate::harness_chat::tests::sse_text;
use crate::other_evas::{answer, overview};
use crate::projects_api::windows_pipe;
use eva_local::windows_projects::{work, WORK_LOCATOR};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Duration};

async fn exchange(data: &Path, ask: Value) -> Value {
    let data = data.to_owned();
    tokio::task::spawn_blocking(move || {
        let (status, body) = work(&data, &ask, Duration::from_secs(15)).unwrap().unwrap();
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap()
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn windows_work_pipe_runs_a_session_and_checks_each_command() {
    let there = there(vec![
        sse_text("The project opened."),
        sse_text("Still here."),
    ]);
    let state = &there.st;
    let data = state.db.data_dir();
    let open = || overview::own(state, vec![]).unwrap();
    let door = || Door::new(Arc::clone(&state.terminal));
    let send = |ask| exchange(&data, ask);
    let options = json!({"do": "work_options", "whole": true});

    assert!(!open().can("work"));
    let mut disabled = state.clone();
    Arc::make_mut(&mut disabled.cfg).server.local_socket = false;
    assert!(windows_pipe::start_work(disabled, door()).is_err());
    let mut gated = state.clone();
    Arc::make_mut(&mut gated.cfg)
        .server
        .cf_access_allowed_emails = vec!["owner@example.com".into()];
    assert!(windows_pipe::start_work(gated, door()).is_err());
    assert!(work(&data, &options, Duration::from_secs(1))
        .unwrap()
        .is_none());
    let service = windows_pipe::start_work(state.clone(), door()).unwrap();
    assert!(["work", "run", "work_whole"]
        .into_iter()
        .all(|word| open().can(word)));
    assert_eq!(
        answer::received(state.clone(), options.clone(), false).await["no"],
        "only_by_command"
    );
    for verb in [
        "open",
        "agent_send",
        "chats_list",
        "session_stop",
        "unknown",
    ] {
        assert_eq!(send(json!({"do": verb})).await["no"], "unreadable");
    }
    assert_eq!(
        send(json!({"do":"work_options", "below":"../other"})).await["no"],
        "unreadable"
    );
    let choices = send(options).await;
    assert_eq!(
        choices["answer"]["projects"][0]["folder"], "~/demo-repo",
        "{choices}"
    );

    let mut start = json!(there.start(1, "Open this project."));
    start["whole"] = json!(true);
    let opened = send(start.clone()).await;
    let id = opened["answer"]["session"].as_str().expect("session id");
    assert_eq!(
        send(start).await,
        opened,
        "a repeated ticket must not start a second session"
    );
    let read = |after, wait| {
        send(json!({"do":"session_read", "whole":true, "id":id, "after":after, "wait":wait}))
    };
    let mut after = 0_u64;
    for (turn, text) in ["The project opened.", "Still here."]
        .into_iter()
        .enumerate()
    {
        if turn > 0 {
            let say = json!({"do":"session_say", "id":id, "text":"Are you still there?", "ticket":ticket(2), "whole":true});
            let (watch, sent) = tokio::join!(read(after, 5), send(say));
            assert_eq!(sent["ok"], true, "{sent}");
            assert!(watch["answer"]["number"].as_u64().unwrap() > after);
        }
        let mut heard = false;
        for _ in 0..12 {
            let seen = read(after, 1).await;
            let news = &seen["answer"];
            after = news["number"].as_u64().expect("last event");
            heard |= news["events"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["text"] == text);
            if news["state"] == "idle" && heard {
                break;
            }
        }
        assert!(heard, "{text}");
    }
    let run = json!({"do":"run", "command":"Get-Location", "project":there.project, "ticket":ticket(3), "seconds":10});
    let ran = send(run).await;
    assert_eq!(ran["answer"]["code"], 0, "{ran}");
    assert!(ran["answer"]["output"]
        .as_str()
        .unwrap()
        .contains("demo-repo"));

    let make = "New-Item -ItemType Directory 'test folder'";
    let ask = send(json!({"do":"run_ask", "command":make})).await;
    let stamp = ask["answer"]["stamp"].as_str().expect("approval stamp");
    let made = there.home.join("test folder");
    let mut run = json!({"do":"run", "ticket":ticket(4), "command":make, "seconds":10, "yes":true, "stamp":stamp});
    assert!(!made.exists());
    let done = send(run.clone()).await;
    assert_eq!(done["answer"]["code"], 0, "{done}");
    assert!(made.is_dir());
    assert_eq!(send(run.clone()).await, done);
    run["ticket"] = json!(ticket(5));
    assert_eq!(send(run).await["no"], "changed");
    let refused = send(json!({"do":"run_ask", "command":"Remove-Item -Recurse $HOME"})).await;
    assert_eq!(refused["answer"]["state"], "refused");
    there.sessions().end_session("owner", id).await.unwrap();
    service.abort();
    let _ = service.await;
    assert!(!data.join(WORK_LOCATOR).exists());
    assert!(!open().can("run"));
}
