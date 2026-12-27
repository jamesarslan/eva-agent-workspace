//! What Eva Native can read, through Eva's relay, about who is at work on a person's own server.
use super::*;
use axum::routing::get;
use std::sync::atomic::AtomicBool;

async fn look(url: &str) -> (u16, String) {
    let url = url.to_string();
    tokio::task::spawn_blocking(move || match ureq::get(&url).call() {
        Ok(reply) | Err(ureq::Error::Status(_, reply)) => (reply.status(), reply.into_string().unwrap()),
        Err(err) => panic!("{err}"),
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn eva_native_sees_who_is_at_work_and_no_word_of_theirs() {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let slots = || async { axum::Json(json!([{"id": 0, "is_processing": true, "prompt": MARKER, "next_token": [{"n_decoded": 7}]}])) };
    tokio::spawn(async move { axum::serve(listener, axum::Router::new().route("/slots", get(slots))).await.unwrap() });

    let scratch = Scratch::new();
    let (accounts, _) = scratch.accounts(0);
    for (path, keyless, native, tells) in [
        ("/v1", true, true, true),
        ("/v1", true, false, false),
        ("/v1", false, true, false),
        ("/proxy/v1", true, true, false),
    ] {
        let id = Uuid::new_v4().simple().to_string();
        let (vault_slot, key) = if keyless { (String::new(), "") } else { (format!("lane:{id}"), A) };
        let rec = crate::local::SharedProviderRecord {
            account_id: None, id, label: format!("Local {path} {keyless} {native}"),
            provider: "openai_compat".into(), model: "demo-model".into(), base_url: format!("{server}{path}"),
            vault_slot, reasoning_effort: String::new(), created_at: String::new(), keyless, enabled: true,
        };
        crate::local::save_shared_provider(&accounts.db, "owner", &rec, key, false, false).unwrap();
        let bridge = Bridge::chat(accounts.clone(), &format!("shared:{}", rec.id), crate::config::ChatEngine::Harness).await.unwrap();
        if native {
            bridge.pin_native_chat().unwrap();
        }
        let url = format!("{}/slots", bridge.base.strip_suffix("/v1").unwrap());
        let (status, text) = look(&url).await;
        assert_eq!(status, if tells { 200 } else { 404 }, "{path} {keyless} {native}");
        assert!(!text.contains(MARKER));
        if tells {
            assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), json!([{"is_processing": true, "next_token": [{"n_decoded": 7}]}]));
            bridge.close();
        }
    }
}

/// A server that answers no chat request before `open` is set or half a minute is over, and the number of requests it has.
async fn slow_server() -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let server = format!("http://{}/v1", listener.local_addr().unwrap());
    let (asked, open) = (Arc::<AtomicUsize>::default(), Arc::<AtomicBool>::default());
    let (count, wait) = (Arc::clone(&asked), Arc::clone(&open));
    // Read the whole POST before counting it. Dropping a late body can reset the response stream.
    let chat = move |_: axum::body::Bytes| {
        let (count, wait) = (Arc::clone(&count), Arc::clone(&wait));
        async move {
            count.fetch_add(1, Ordering::SeqCst);
            for _ in 0..6000 {
                if wait.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            ([("content-type", "text/event-stream")], "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Done.\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n")
        }
    };
    let router = axum::Router::new()
        .route("/v1/chat/completions", axum::routing::post(chat.clone()))
        .route("/v1/messages", axum::routing::post(chat.clone()))
        .route("/v1/responses", axum::routing::post(chat));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (server, asked, open)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_persons_own_server_gets_as_many_requests_of_eva_native_as_it_has_places() {
    let scratch = Scratch::new();
    let (accounts, _) = scratch.accounts(0);
    // A server that wants a key says how many places it has too, and the helpers go by that.
    for (places, native, keyless, at_once) in
        [(Some(3), true, true, 3), (Some(3), true, false, 3), (Some(3), false, true, 1), (Some(1), true, true, 1), (None, true, true, 1)]
    {
        let (server, asked, open) = slow_server().await;
        if let Some(places) = places {
            eva_harness::set_places(&server, "demo-model", places);
        }
        let id = Uuid::new_v4().simple().to_string();
        let (vault_slot, key) = if keyless { (String::new(), "") } else { (format!("lane:{id}"), A) };
        let rec = crate::local::SharedProviderRecord {
            account_id: None, id, label: format!("Local {places:?} {native} {keyless}"),
            provider: "openai_compat".into(), model: "demo-model".into(), base_url: server,
            vault_slot, reasoning_effort: String::new(), created_at: String::new(), keyless, enabled: true,
        };
        crate::local::save_shared_provider(&accounts.db, "owner", &rec, key, false, false).unwrap();
        let bridge = Bridge::chat(accounts.clone(), &format!("shared:{}", rec.id), crate::config::ChatEngine::Harness).await.unwrap();
        if native {
            bridge.pin_native_chat().unwrap();
        }
        bridge.enable().unwrap();
        let ask = || {
            let url = format!("{}/chat/completions", bridge.base);
            tokio::task::spawn_blocking(move || {
                let body = json!({"model": "demo-model", "stream": true, "messages": [{"role": "user", "content": "Hello"}]});
                match ureq::post(&url).send_json(body) {
                    Ok(reply) | Err(ureq::Error::Status(_, reply)) => (reply.status(), reply.into_string().unwrap()),
                    Err(err) => panic!("{err}"),
                }
            })
        };
        let mut taken = Vec::new();
        for n in 1..=at_once {
            taken.push(ask());
            while asked.load(Ordering::SeqCst) < n {
                assert!(!taken[n - 1].is_finished(), "request {n} did not reach the server: {places:?} {native} {keyless}");
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        }
        // One more than there are places is told so, and the server never sees it.
        let (status, text) = ask().await.unwrap();
        assert!(status >= 400 && text.contains(MODEL_BUSY), "{places:?} {native} {keyless}: {status} {text}");
        assert_eq!(asked.load(Ordering::SeqCst), at_once);
        open.store(true, Ordering::SeqCst);
        for one in taken {
            let (status, text) = one.await.unwrap();
            assert!(status == 200 && text.contains("Done."), "{status} {text}");
        }
        bridge.close();
    }
}

/// The routes for the services' own interfaces share the one place of an account, whatever a server
/// nearby says about its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_at_anthropic_or_openai_gets_one_request_at_a_time() {
    let question = json!([{"role": "user", "content": [{"type": "text", "text": "Hello"}]}]);
    for (address, route, body) in [
        (own_api::ANTHROPIC, "messages", json!({"model": "demo-model", "max_tokens": 5, "stream": true, "messages": question})),
        (own_api::OPENAI, "responses", json!({"model": "demo-model", "stream": true, "store": false, "input": question})),
    ] {
        let scratch = Scratch::new();
        let (server, asked, open) = slow_server().await;
        eva_harness::set_places(&server, "demo-model", 3);
        let bridge = own_api::bridge_to(&scratch, &server, address, crate::config::ChatEngine::Harness).await;
        bridge.pin_native_chat().unwrap();
        bridge.enable().unwrap();
        let url = format!("{}/{route}", bridge.base);
        let first = tokio::spawn(post_model_owned(url.clone(), body.clone()));
        while asked.load(Ordering::SeqCst) < 1 {
            assert!(!first.is_finished(), "{route}: the first request did not reach the service");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        let (status, text) = post_model(&url, body).await;
        assert!(status >= 400 && text.contains(MODEL_BUSY), "{route}: {status} {text}");
        assert_eq!(asked.load(Ordering::SeqCst), 1, "{route}");
        open.store(true, Ordering::SeqCst);
        assert_eq!(first.await.unwrap().0, 200, "{route}");
        bridge.close();
    }
}

async fn post_model_owned(url: String, body: Value) -> (u16, String) {
    post_model(&url, body).await
}
