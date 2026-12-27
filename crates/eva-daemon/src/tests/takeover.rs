//! What happens to a message when the account of the default model cannot answer.
use super::*;
use crate::model_connections::tests::{with_trouble, Trouble};
use config::LaneChoice;

struct Answer {
    status: u16,
    frames: Vec<(String, Value)>,
    raw: String,
    /// How often the model of the settings file was asked.
    asked: usize,
    saved: Vec<crate::db::ChatMessage>,
    /// The row of the account on the Models page afterwards.
    account: Value,
}

impl Answer {
    fn notice(&self) -> Option<&Value> {
        let reply = &self.frames.iter().find(|(event, _)| event == "reply")?.1;
        reply["notices"].as_array()?.iter().find(|notice| notice["kind"] == "agent_backup")
    }
}

/// One message to the default model, a model of an account in this trouble. The settings file has a
/// model that works, unless `alone`. `route` names the account, as the page does.
async fn message(trouble: Trouble, takes_over: Option<bool>, alone: bool, route: bool) -> Answer {
    let dir = tempfile::tempdir().unwrap();
    let (url, asked) = spawn_mock_openai(|_, _| MockReply::Immediate {
        status: 200,
        content_type: "text/event-stream",
        body: openai_sse_text(&["The next one answered."]),
    })
    .await;
    let mut state = offline_state(dir.path());
    let mut cfg = (*state.cfg).clone();
    cfg.chat_engine = config::ChatEngine::Harness;
    cfg.models.tier2_windows_gpu.enabled = false;
    cfg.models.tier4_fedora_local.enabled = false;
    cfg.lanes = if alone { Vec::new() } else { vec![make_openai_lane("backup", "Backup Lane", &url, "gemini-4-neon", false)] };
    cfg.lane_choice.set(Some(LaneChoice { takes_over, ..Default::default() }));
    state.cfg = Arc::new(cfg);
    let mut manager = work_sessions::WorkSessionManager::new(Arc::clone(&state.cfg), state.db.clone());
    let (accounts, id) = with_trouble(Arc::clone(&state.cfg), state.db.clone(), trouble);
    manager.accounts = accounts;
    state.work_sessions = Some(Arc::new(manager));
    let defaults = json!({"local": {"eva": {"default_account_id": id, "default_preset": format!("lane:{id}")}}});
    state.db.open_conn().unwrap()
        .execute("INSERT INTO settings(key,value,updated_at) VALUES('harness.defaults',?1,'')", [defaults.to_string()]).unwrap();
    let db = state.db.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, build_router(state)).await.unwrap() });
    let mut body = json!({"message": "hello", "thread_id": "th-one", "notices": "separate", "chat_engine": "harness"});
    if route {
        body["route"] = json!({"agent": "harness", "profile_id": id, "confirm_history": false});
    }
    let (status, raw, menu) = tokio::task::spawn_blocking(move || {
        let path = if route { "chat/routed/stream" } else { "chat/stream" };
        let sent = authed_post(&format!("{base}/api/dots/eva/{path}"))
            .set("Content-Type", "application/json")
            .set("x-eva-agent-revision", "0")
            .set("x-eva-latest-message-id", "0")
            .send_string(&body.to_string());
        let reply = match sent {
            Ok(reply) | Err(ureq::Error::Status(_, reply)) => reply,
            Err(error) => panic!("{error}"),
        };
        let (status, raw) = (reply.status(), reply.into_string().unwrap());
        let menu = authed_get(&format!("{base}/api/local/model-menu")).call().unwrap().into_string().unwrap();
        (status, raw, serde_json::from_str::<Value>(&menu).unwrap())
    })
    .await
    .unwrap();
    server.abort();
    let frames = if status == 200 { sse_frames(&raw) } else { Vec::new() };
    let asked = asked.lock().unwrap().len();
    let account = menu["accounts"].as_array().unwrap().iter().find(|a| a["id"] == id.as_str()).cloned().unwrap_or_default();
    Answer { status, frames, raw, asked, saved: db.list_messages_for_thread("eva", "th-one", 9).unwrap(), account }
}

#[tokio::test]
async fn an_account_that_cannot_answer_hands_the_message_to_the_next_model() {
    for (trouble, why, fix) in [
        (Trouble::Refused, "OpenRouter rejected this sign-in.", Some("sign_in")),
        (Trouble::PlanUsedUp, "OpenRouter requires payment (402).", Some("account")),
        (Trouble::Away, "OpenRouter is unavailable.", None),
        (Trouble::KeyGone, "This model connection is unavailable.", Some("sign_in")),
        (Trouble::RefusedInTheChat, "OpenRouter rejected this sign-in.", Some("sign_in")),
    ] {
        for route in [true, false] {
            let answer = message(trouble, Some(true), false, route).await;
            let what = format!("{trouble:?} route={route}: {}", answer.raw);
            assert_eq!((answer.status, answer.asked), (200, 1), "{what}");
            assert_eq!(answer.saved.last().map(|m| m.content.as_str()), Some("The next one answered."), "{what}");
            // The line says in one sentence each who wrote this and what was wrong.
            let notice = answer.notice().unwrap_or_else(|| panic!("{what}"));
            assert_eq!(notice["text"], format!("Free did not answer, so Gemini 4 Neon took over. {why}"), "{what}");
            assert_eq!(notice["data"]["fix"].as_str(), fix, "{what}");
            assert_eq!(notice["data"]["account"].is_string(), fix.is_some(), "{what}");
            // The row of the account says the same. A missing key shows there by itself.
            let (problem, asked) = if trouble == Trouble::KeyGone { ("", false) } else { (why, true) };
            assert_eq!(answer.account["problem"], problem, "{what}");
            assert_eq!(answer.account["checked_at"].as_i64().unwrap() > 0, asked, "{what}");
        }
    }
}

#[tokio::test]
async fn an_account_that_cannot_answer_stops_the_message_when_nothing_may_take_over() {
    for (trouble, takes_over, alone) in [
        // The owner did not say so, said no, or has no other model.
        (Trouble::Refused, None, false),
        (Trouble::Refused, Some(false), false),
        (Trouble::Away, Some(false), false),
        (Trouble::KeyGone, None, false),
        (Trouble::Refused, Some(true), true),
    ] {
        for route in [true, false] {
            let answer = message(trouble, takes_over, alone, route).await;
            let what = format!("{trouble:?} {takes_over:?} route={route}: {}", answer.raw);
            assert_eq!((answer.status, answer.asked), (409, 0), "no other provider hears of it. {what}");
            assert!(answer.saved.is_empty(), "nothing was sent. {what}");
        }
    }
}

#[tokio::test]
async fn an_account_that_answers_has_no_problem() {
    let answer = message(Trouble::None, Some(true), false, true).await;
    assert_eq!((answer.status, answer.asked), (200, 0), "{}", answer.raw);
    assert!(answer.notice().is_none(), "{}", answer.raw);
    assert_eq!((&answer.account["problem"], &answer.account["checked_at"]), (&json!(""), &json!(0)));
}
