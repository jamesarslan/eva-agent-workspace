//! Exercise the real linked turn, DB, renderer and HTTP bridge with two
//! synthetic senders. Only the model and WhatsApp endpoints are simulated.
use super::*;
use axum::{
    http::{HeaderMap, StatusCode},
    routing::post,
    Json,
};
use std::os::unix::fs::MetadataExt;

const FIRST: &str = "15550120001";
const SECOND: &str = "15550120002";

fn model_answer(i: usize) -> String {
    let study =
        |n| json!({"kind":"chart","title":"Study hours","labels":["Mon","Tue"],"values":[3,n]});
    let (caption, spec) = match i {
        0 => ("Five hours", study(2)),
        1 => (
            "My report",
            json!({"kind":"pdf","title":"Garden plan","text":"Three new trees."}),
        ),
        2 => ("Seven hours", study(4)),
        3 => ("No confirmation", study(5)),
        4 => ("Timeout", study(6)),
        5 => (
            "Short answer",
            json!({"kind":"chart","title":"Invalid","filePath":"private"}),
        ),
        6 => return "Just text".into(),
        8 => return "Private text from a closed chat".into(),
        9 => ("Artwork", json!({"kind":"image","prompt":"A lighthouse"})),
        _ => ("Revoked", study(7)),
    };
    json!({"caption":caption,"eva_visual":spec}).to_string()
}

async fn ask(hub: &Hub, s: &Arc<Session>, id: &str, text: &str) {
    let peer = s.lock().link.peer.clone();
    let msg = Incoming {
        id: id.into(),
        peer,
        sent: Utc::now().timestamp(),
        text: text.into(),
    };
    transport::receive(hub, s, msg).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while s.lock().active.is_some() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn linked_visual_replies_preserve_corrections_and_never_repeat_uncertain_sends() {
    let tmp = tempfile::tempdir().unwrap();
    let (base, calls) = crate::tests::spawn_scripted_openai_server(|path, i, _| {
        let data = if path == "/health" {
            json!({"status":"ok"})
        } else {
            json!({"model":"sample","choices":[{"index":0,"message":{"role":"assistant",
                "content":model_answer(i)},"finish_reason":"stop"}]})
        };
        (StatusCode::OK, "application/json", data.to_string())
    })
    .await;
    let sent = Arc::new(Mutex::new(Vec::new()));
    let images = sent.clone();
    let texts = sent.clone();
    let revoke = Arc::new(Mutex::new(None::<Arc<Session>>));
    let before_send = revoke.clone();
    let proof = move |h: HeaderMap| async move {
        if let Some(s) = before_send.lock().unwrap().take() {
            s.close();
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, &[b'x'; 32]);
        let tag = hmac::sign(&key, h["x-hermes-bridge-challenge"].as_bytes());
        let signature = tag
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        Json(json!({"authProof":signature}))
    };
    let text = move |Json(v): Json<Value>| async move {
        texts.lock().unwrap().push(v);
        Json(json!({"success":true,"messageId":"text"}))
    };
    let media = move |Json(v): Json<Value>| async move {
        let path = v["filePath"].as_str().unwrap();
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(std::fs::metadata(path).unwrap().mode() & 0o077, 0);
        if v["mediaType"] == "image" {
            assert!(path.ends_with(".png"));
            assert_eq!(eva_files::image_type(&bytes), Some("image/png"));
        } else {
            assert!(path.ends_with(".pdf") && eva_files::is_pdf(&bytes));
        }
        let reply = match v["caption"].as_str().unwrap() {
            "Timeout" => (StatusCode::GATEWAY_TIMEOUT, Json(json!({}))),
            "No confirmation" => (StatusCode::OK, Json(json!({"success":true}))),
            _ => (
                StatusCode::OK,
                Json(json!({"success":true,"messageId":"accepted"})),
            ),
        };
        images.lock().unwrap().push(v);
        reply
    };
    let app = Router::new()
        .route("/auth-proof", get(proof))
        .route("/send", post(text))
        .route("/send-media", post(media));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let bridge = Arc::new(Bridge {
        port: listener.local_addr().unwrap().port(),
        number: "15550120000".into(),
        token: "x".repeat(32),
        allowed: vec![FIRST.into(), SECOND.into()],
        source: None,
    });
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let start = |read_only| {
        let mut st = crate::tests::offline_state(tmp.path());
        let cfg = Arc::make_mut(&mut st.cfg);
        cfg.chat_engine = crate::config::ChatEngine::Harness;
        cfg.agents.clear();
        cfg.lanes = vec![crate::tests::make_openai_lane(
            "local",
            "Studio",
            &format!("{base}/v1"),
            "sample",
            read_only,
        )];
        (Hub::new(st, bridge.clone(), 0), bridge.sessions())
    };
    {
        let (hub, sessions) = start(false);
        let a = &sessions[FIRST];
        let b = &sessions[SECOND];
        for (session, text) in [(a, "/remember Prefer green charts"), (b, "/remember Prefer blue charts")] {
            let link = session.lock().link.clone();
            assert!(conversation::dispatch(&hub, session, &link, text, None).unwrap().contains("Saved"));
        }
        ask(&hub, a, "same", "Send me a chart to compare my study hours").await;
        ask(&hub, b, "same", "Send a garden PDF to me").await;
        ask(&hub, a, "correction", "Change Tuesday to four").await;
        assert!(!a.lock().send_failed && !b.lock().send_failed);
        ask(&hub, a, "uncertain", "Change Tuesday again").await;
        assert!(a.lock().send_failed);
        ask(&hub, a, "uncertain", "Change Tuesday again").await;
        ask(&hub, b, "timeout", "A new chart").await;
        assert!(b.lock().send_failed);
        let id = a.lock().link.id.clone();
        let thread: String = hub
            .st
            .db
            .open_conn()
            .unwrap()
            .query_row(
                "SELECT thread FROM messaging_chats WHERE link=?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        let history = hub
            .st
            .db
            .list_messages_for_thread("eva", &thread, 12)
            .unwrap();
        assert_eq!(history.len(), 6);
        assert_eq!(history[1].content, "Five hours");
        assert_eq!(history[3].content, "Seven hours");
        assert!(history[3]
            .notices
            .iter()
            .any(|n| n.text.contains("accepted")));
        assert!(history[5]
            .notices
            .iter()
            .any(|n| n.text.contains("uncertain")));
        assert!(hub.st.db.list_approvals(100).unwrap().is_empty());
    }
    let (hub, sessions) = start(false);
    let a = &sessions[FIRST];
    let b = &sessions[SECOND];
    ask(&hub, a, "uncertain", "Change Tuesday again").await;
    ask(&hub, b, "timeout", "A new chart").await;
    ask(&hub, a, "correction", "Change Tuesday to four").await;
    assert_eq!(sent.lock().unwrap().len(), 5);
    assert_eq!(calls.lock().unwrap().len(), 5);
    ask(&hub, a, "bad", "Try an invalid file").await;
    ask(&hub, b, "next", "Tell me in plain text").await;
    *revoke.lock().unwrap() = Some(a.clone());
    ask(&hub, a, "revoked", "A final chart").await;
    assert!(a.closed());
    *revoke.lock().unwrap() = Some(b.clone());
    ask(&hub, b, "revoked-text", "A final text answer").await;
    assert!(b.closed());
    let requests = calls.lock().unwrap().clone();
    assert_eq!(requests.len(), 9);
    for (i, request) in requests.iter().enumerate() {
        let first = matches!(i, 0 | 2 | 3 | 5 | 7);
        let body = request.to_string();
        assert_eq!(body.contains("Prefer green charts"), first);
        assert_eq!(body.contains("Prefer blue charts"), !first);
    }
    assert!(requests.iter().all(|r| r.get("tools").is_none()));
    assert!(requests[2].to_string().contains("Study hours"));
    assert!(!requests[2].to_string().contains("Garden plan"));
    assert!(!requests[1].to_string().contains("Study hours"));
    let results = sent.lock().unwrap().clone();
    assert_eq!(results.len(), 7);
    for (i, (peer, kind)) in [
        (FIRST, "image"),
        (SECOND, "document"),
        (FIRST, "image"),
        (FIRST, "image"),
        (SECOND, "image"),
    ]
    .iter()
    .enumerate()
    {
        let request = &results[i];
        assert_eq!(request["chatId"], format!("{peer}@s.whatsapp.net"));
        assert_eq!(request["mediaType"], *kind);
        assert!(!std::path::Path::new(request["filePath"].as_str().unwrap()).exists());
    }
    assert_eq!(results[2]["caption"], "Seven hours");
    assert!(results[5]["message"]
        .as_str()
        .unwrap()
        .starts_with("Short answer"));
    assert!(!results[5]["message"].as_str().unwrap().contains("filePath"));
    assert_eq!(results[6]["message"], "Just text");

    let (hub, sessions) = start(true);
    let home = hub.st.db.data_dir();
    // Even on regression, an unavailable ledger prevents reaching a provider.
    std::fs::write(home.join("image-usage"), b"unavailable").unwrap();
    let grant = eva_images::Choice {
        model: eva_images::Model::Automatic, whatsapp: true, ..Default::default()
    };
    eva_images::save(&home, grant, None, None).unwrap();
    let link = sessions[FIRST].lock().link.clone();
    assert!(conversation::dispatch(&hub, &sessions[FIRST], &link, "/new", None).is_some());
    ask(&hub, &sessions[FIRST], "read-only", "Make a realistic photo").await;
    assert!(sent.lock().unwrap().last().unwrap()["message"].as_str().unwrap().contains("AI images aren’t available"));
    server.abort();
}
