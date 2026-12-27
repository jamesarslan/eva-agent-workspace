//! A local server can be restarted with different limits without changing its
//! model name. Read the active per-slot window once per private CLI launch.
use super::{Provider, Revision};
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

pub(super) const DEFAULT_WINDOW: u32 = 32_768;
const MAX_PROPS: usize = 256 * 1024;
const MAX_SLOTS: u64 = 4 * 1024 * 1024;
/// How long a provider may send nothing while it answers.
pub(super) const SILENCE: Duration = Duration::from_secs(eva_router::DEFAULT_SILENCE_TIMEOUT_SECS);

/// A name such as `gpu-box` may be a computer nearby. That is enough to be patient with it, and not
/// enough to call it local.
fn maybe_near(saved: &crate::local::SharedProviderRecord) -> bool {
    saved.local_server() || eva_harness::is_nearby(&saved.base_url)
}

fn endpoint(revision: &Revision) -> Option<String> {
    let saved = revision.shared.as_ref()?;
    // Never discover endpoints on a remote provider or pass credentials to a
    // separate route. Custom paths may be reverse proxies for other services.
    if saved.provider != "openai_compat"
        || !saved.keyless
        || !saved.enabled
        || !maybe_near(saved)
        || !saved.supported()
    {
        return None;
    }
    beside_v1(&saved.base_url, "/props")
}

/// `path` on the server of a saved address. None behind a path that Eva does not know.
fn beside_v1(base: &str, path: &str) -> Option<String> {
    let mut url = url::Url::parse(base).ok()?;
    if !matches!(
        url.path().trim_end_matches('/'),
        "" | "/v1" | "/v1/chat/completions"
    ) {
        return None;
    }
    url.set_path(path);
    Some(url.into())
}

pub(super) async fn window(provider: std::sync::Arc<dyn Provider>, revision: &Revision) -> u32 {
    let Some(url) = endpoint(revision) else {
        return DEFAULT_WINDOW;
    };
    let model = revision.model().to_owned();
    tokio::task::spawn_blocking(move || {
        let props = provider.local_props(&url)?;
        // Never use the training limit or divide the per-slot value again.
        if props["model_alias"].as_str()? != model {
            return None;
        }
        let n = props["default_generation_settings"]["n_ctx"].as_u64()?;
        (2048..=1_048_576).contains(&n).then_some(n as u32)
    })
    .await
    .ok()
    .flatten()
    .unwrap_or(DEFAULT_WINDOW)
}

pub(super) fn fetch(url: &str) -> Option<Value> {
    let response = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .redirects(0)
        .timeout(Duration::from_secs(2))
        .build()
        .get(url)
        .call()
        .ok()?;
    if response.status() != 200 {
        return None;
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_PROPS as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_PROPS {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// Where a person's own server nearby shows its places. A server with a key is not asked, because
/// the key goes with chat requests only.
pub(super) fn slots_url(revision: &Revision) -> Option<String> {
    let saved = revision.shared.as_ref()?;
    if !saved.keyless || !saved.enabled || !saved.supported() || !eva_harness::is_nearby(&saved.base_url) {
        return None;
    }
    beside_v1(&saved.base_url, "/slots")
}

/// The places of a llama.cpp server: which one is at work, and whether it writes already. The list
/// can hold words of other conversations, and those stay here. An error is the status to pass on.
pub(super) fn slots(url: &str) -> Result<Value, StatusCode> {
    let agent = ureq::AgentBuilder::new().try_proxy_from_env(false).redirects(0).timeout(Duration::from_secs(8)).build();
    let response = agent.get(url).call().map_err(|err| match err {
        ureq::Error::Transport(_) | ureq::Error::Status(503, _) => StatusCode::SERVICE_UNAVAILABLE,
        ureq::Error::Status(..) => StatusCode::NOT_FOUND,
    })?;
    let list: Vec<Value> = serde_json::from_reader(response.into_reader().take(MAX_SLOTS)).map_err(|_| StatusCode::NOT_FOUND)?;
    Ok(list.iter().map(|slot| json!({"is_processing": slot["is_processing"], "next_token": written(slot)})).collect())
}

/// How many tokens a place has written, in the shape of the list it comes from.
fn written(slot: &Value) -> Value {
    let next = &slot["next_token"];
    json!([{"n_decoded": next[0].get("n_decoded").or(next.get("n_decoded"))}])
}

pub(super) fn output(window: u32) -> u32 {
    // Leave room for the tool instructions even on a small local server.
    (window / 4).min(if window >= 65_536 { 8192 } else { 4096 })
}

/// A local server can spend minutes reading a long conversation before it
/// emits its first token. Give large prompts a bounded prefill budget. Keep
/// short requests and the connection timeout unchanged. A hosted service that
/// does not show that its model thinks gets longer for the first word.
pub(super) fn silence(saved: &crate::local::SharedProviderRecord, bytes: usize) -> Duration {
    let extra = if saved.keyless && maybe_near(saved) {
        // Payload length is a cost estimate only, never a token or context limit.
        eva_harness::reading_time(bytes, eva_harness::readers(&saved.base_url))
    } else {
        Duration::ZERO
    };
    eva_harness::first_word_wait(&saved.base_url, SILENCE) + extra
}

/// `wait` limits each silent stretch. An answer that keeps coming may take as long as it needs.
pub(super) fn streaming(wait: Duration) -> ureq::AgentBuilder {
    ureq::AgentBuilder::new()
        .user_agent(concat!("Eva/", env!("CARGO_PKG_VERSION")))
        .redirects(0)
        .timeout_connect(Duration::from_secs(7))
        .timeout_read(wait)
        .timeout_write(wait)
}

#[cfg(test)]
mod tests {
    use super::super::{ChatResult, Result};
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    fn saved(base: &str) -> Revision {
        Revision {
            generation: 1,
            digest: [0; 32],
            shared: Some(crate::local::SharedProviderRecord {
                provider: "openai_compat".into(),
                base_url: base.into(),
                label: "Local".into(),
                id: "local".into(),
                model: "on-device".into(),
                enabled: true,
                keyless: true,
                vault_slot: String::new(),
                account_id: None,
                created_at: String::new(),
                reasoning_effort: "auto".into(),
            }),
        }
    }

    struct Props(Value);
    impl Provider for Props {
        fn check(&self, _: &str) -> Result<()> {
            unreachable!()
        }
        fn exchange(&self, _: &str, _: &str) -> Result<String> {
            unreachable!()
        }
        fn chat(&self, _: &str, _: Value) -> ChatResult {
            unreachable!()
        }
        fn local_props(&self, url: &str) -> Option<Value> {
            assert_eq!(url, "http://127.0.0.1:12345/props");
            Some(self.0.clone())
        }
    }

    #[test]
    fn long_local_prefill_is_bounded_and_never_extends_a_hosted_deadline() {
        let mut record = saved("http://127.0.0.1:12345/v1").shared.unwrap();
        assert_eq!(silence(&record, 8192).as_secs(), 600);
        assert!(silence(&record, 40_000).as_secs() >= 840);
        assert_eq!(silence(&record, usize::MAX).as_secs(), 3180);
        // A server with several places reads other long requests too, and still gets no more than that.
        record.base_url = "http://127.0.0.1:12346/v1".into();
        eva_harness::set_places(&record.base_url, "demo-model", 4);
        assert_eq!(silence(&record, 8192 + 12_800).as_secs(), 600 + 400);
        assert_eq!(silence(&record, usize::MAX).as_secs(), 3180);
        record.keyless = false;
        assert_eq!(silence(&record, 100_000).as_secs(), 600);
        record.base_url = "https://example.com/v1".into();
        record.keyless = true;
        assert_eq!(silence(&record, 100_000).as_secs(), 600);
        // It sends nothing while a model thinks.
        record.base_url = "https://api.openai.com/v1".into();
        assert_eq!(silence(&record, 100_000).as_secs(), 600);
    }

    #[tokio::test]
    async fn only_exact_active_slot_limits_override_the_profile() {
        let revision = saved("http://127.0.0.1:12345/v1");
        for (alias, n, expected) in [
            ("on-device", json!(196608), 196608),
            ("on-device", json!(262144), 262144),
            ("on-device", json!(8192), 8192),
            ("on-device", json!(0), DEFAULT_WINDOW),
            ("on-device", json!(1048577), DEFAULT_WINDOW),
            ("on-device", json!("65536"), DEFAULT_WINDOW),
            ("other", json!(131072), DEFAULT_WINDOW),
        ] {
            let props = json!({"model_alias":alias, "total_slots":4, "n_ctx_train":999999,
                               "default_generation_settings":{"n_ctx":n}});
            assert_eq!(window(Arc::new(Props(props)), &revision).await, expected);
        }
        assert_eq!(
            window(Arc::new(Props(Value::Null)), &revision).await,
            DEFAULT_WINDOW
        );
        assert_eq!(output(2048), 512);
        assert_eq!(output(DEFAULT_WINDOW), 4096);
        assert_eq!(output(131072), 8192);
    }

    #[test]
    fn discovery_never_expands_a_remote_account_or_custom_route() {
        for url in [
            "https://example.com/v1",
            "http://127.0.0.1.example.com/v1",
            "http://127.0.0.1:12345/proxy/v1",
            "http://127.0.0.1:12345/v1?foo=1",
            "http://user@127.0.0.1:12345/v1",
        ] {
            assert!(endpoint(&saved(url)).is_none());
        }
        let mut r = saved("http://[::1]:12345/v1/chat/completions");
        assert_eq!(endpoint(&r).as_deref(), Some("http://[::1]:12345/props"));
        r.shared.as_mut().unwrap().keyless = false;
        assert!(endpoint(&r).is_none());
        r.shared = None;
        assert!(endpoint(&r).is_none());
    }

    #[test]
    fn reads_only_bounded_unauthenticated_loopback_metadata() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
        };
        for (status, size, ok) in [
            ("200 OK", 3, true),
            ("302 Found", 3, false),
            ("200 OK", MAX_PROPS + 1, false),
        ] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/props", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut lines = BufReader::new(&stream).lines().map(|l| l.unwrap());
                assert_eq!(lines.next().unwrap(), "GET /props HTTP/1.1");
                for line in lines.take_while(|line| !line.is_empty()) {
                    assert!(!line.to_ascii_lowercase().starts_with("authorization:"));
                }
                let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {size}\r\nLocation: /other\r\nConnection: close\r\n\r\n{{}}{}", " ".repeat(size-2));
            });
            assert_eq!(fetch(&url).is_some(), ok);
            server.join().unwrap();
        }
    }

    #[test]
    fn a_long_answer_that_keeps_coming_is_not_cut_off_and_a_silent_one_is() {
        use std::io::{BufRead, Write};
        let ask = |pieces: u64, pause: u64| {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut head = std::io::BufReader::new(stream.try_clone().unwrap()).lines();
                while head.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                for _ in 0..pieces {
                    std::thread::sleep(Duration::from_millis(pause));
                    let _ = stream.write_all(b"x");
                }
            });
            let mut text = String::new();
            let read = streaming(Duration::from_millis(300)).build().get(&url).call().unwrap()
                .into_reader().read_to_string(&mut text);
            server.join().unwrap();
            read.map(|_| text).map_err(|e| super::super::timed_out(e.kind()))
        };
        assert_eq!(ask(6, 100), Ok("xxxxxx".into()));
        assert_eq!(ask(1, 700), Err(true));
    }

    #[test]
    fn a_name_that_may_be_nearby_gets_time_to_read_and_is_not_called_local() {
        let saved = |base_url: &str| crate::local::SharedProviderRecord {
            account_id: None, id: "demo".into(), label: "Demo".into(), provider: "openai_compat".into(), model: "demo".into(),
            base_url: base_url.into(), vault_slot: String::new(), reasoning_effort: String::new(), created_at: String::new(),
            keyless: true, enabled: true,
        };
        let long = 4 * 1024 * 1024;
        let outside = silence(&saved("https://models.example.com/v1"), long);
        for (url, local) in [("http://127.0.0.1:8080/v1", true), ("http://gpu-box.internal:8080/v1", true), ("http://gpu-box:8080/v1", false), ("http://gpu-box.lan:8080/v1", false)] {
            assert_eq!(saved(url).local_server(), local, "{url}");
            assert!(silence(&saved(url), long) > outside, "{url}");
        }
    }

    #[test]
    fn saved_connection_relay_defaults_to_600s_silence() {
        assert_eq!(SILENCE, Duration::from_secs(600));
        let local = saved("http://127.0.0.1:12345/v1").shared.unwrap();
        assert_eq!(silence(&local, 8192), Duration::from_secs(600));
        let remote = saved("https://models.example.com/v1").shared.unwrap();
        assert_eq!(silence(&remote, 8192), Duration::from_secs(600));
    }
}
