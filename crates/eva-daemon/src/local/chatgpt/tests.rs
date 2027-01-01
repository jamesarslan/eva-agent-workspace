#[path = "../../../../eva-signin-openai/tests/provider/mod.rs"]
mod provider;

use std::net::SocketAddr;

use eva_turns::plan::sign_in::{Folder, FOLDER};
use provider::{browser, FakeClock, Provider};

use super::*;

/// A running Eva whose OpenAI is a made-up one on this computer.
struct Eva {
    dir: tempfile::TempDir,
    provider: Provider,
    base: String,
}

async fn eva() -> Eva {
    let dir = tempfile::tempdir().unwrap();
    let provider = Provider::start(FakeClock::new(1_800_000_000));
    provider.cfg(|state| state.models = json!({"models": [{"slug": "gpt-demo", "display_name": "GPT Demo", "visibility": "list"}]}));
    let state = crate::tests::state_with_token(dir.path(), "t0k");
    let data = state.db.data_dir();
    plan::use_accounts(&data, provider.accounts(Folder::new(data.join(FOLDER))));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = crate::build_router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Eva { dir, provider, base }
}

impl Eva {
    fn ask(&self, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> (u16, Value) {
        let request = ureq::request(method, &format!("{}/api/local/chatgpt{path}", self.base)).set("Authorization", "Bearer t0k");
        let request = headers.iter().fold(request, |request, (name, value)| request.set(name, value));
        let answer = match body {
            Some(body) => request.send_json(body),
            None => request.call(),
        };
        let answer = match answer {
            Ok(answer) | Err(ureq::Error::Status(_, answer)) => answer,
            Err(error) => panic!("{error}"),
        };
        assert_eq!(answer.header("cache-control"), Some("no-store"), "{path}");
        let status = answer.status();
        let text = answer.into_string().unwrap();
        assert!(!text.contains("acc-secret") && !text.contains("ref-secret"), "{text}");
        (status, serde_json::from_str(&text).unwrap_or(Value::Null))
    }

    fn begin(&self, body: Value) -> Value {
        let (status, begun) = self.ask("POST", "/sign-in", &[], Some(body));
        assert_eq!(status, 200, "{begun}");
        begun
    }

    fn end(&self, begun: &Value) -> Value {
        for _ in 0..200 {
            let (_, now) = self.ask("GET", &format!("/sign-in/{}", begun["id"].as_str().unwrap()), &[], None);
            if now["waiting"] == false {
                return now["result"].clone();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the sign-in did not end");
    }

    fn sign_in(&self, client: &str) -> Value {
        let begun = self.begin(json!({}));
        browser(begun["open"].as_str().unwrap(), client);
        self.end(&begun)
    }
}

async fn with(work: impl FnOnce(Eva) + Send + 'static) {
    let eva = eva().await;
    tokio::task::spawn_blocking(move || work(eva)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_signs_in_uses_the_models_and_signs_out() {
    with(|eva| {
        let (_, none) = eva.ask("GET", "", &[], None);
        assert_eq!((&none["accounts"], &none["button"]), (&json!([]), &json!("Continue with ChatGPT")));
        let done = eva.sign_in("oaiapp_page");
        assert_eq!((&done["ok"], &done["account"]["ready"], &done["welcome"]), (&json!(true), &json!(true), &json!(WELCOME)), "{done}");
        let id = done["account"]["id"].as_str().unwrap();

        let (_, models) = eva.ask("GET", &format!("/models?account={id}"), &[], None);
        assert_eq!(models["models"][0]["lane"], json!(format!("lane:{id}/gpt-demo")), "{models}");
        assert_eq!(models["using"], "Using ChatGPT plan");

        // Eva Native can take it, with the model that the person chose or without one.
        let (cfg, db) = (EvaConfig::default(), EvaDb::open(eva.dir.path().join("eva.db")).unwrap());
        let lent = |choice: &str| crate::agent_profiles::lent::named(&cfg, &db, choice).map(|lane| (lane.label, lane.limits.thinking_level));
        assert_eq!(lent(&format!("{id}/gpt-demo:high")).unwrap(), ("gpt-demo (person@example.com)".into(), "high".into()));
        let offered: Vec<String> = crate::agent_profiles::lent::pickable(&cfg, &db).into_iter().map(|lane| lane.id).filter(|lane| lane.starts_with("cg_")).collect();
        assert_eq!(offered, [id.to_string(), format!("{id}/gpt-demo")]);

        let (_, out) = eva.ask("POST", "/sign-out", &[], Some(json!({"account": id})));
        assert!(out["says"].as_str().unwrap().contains("no longer valid at OpenAI"), "{out}");
        assert_eq!(lent(id).unwrap_err(), "Eva's own ChatGPT sign-in has ended. Sign in to ChatGPT again, or choose another model.");
        let (_, kept) = eva.ask("GET", "", &[], None);
        assert_eq!((&kept["accounts"][0]["label"], &kept["accounts"][0]["signed_in"]), (&json!("person@example.com"), &json!(false)));
        eva.ask("POST", "/sign-out", &[], Some(json!({"account": id, "remove": true})));
        assert_eq!(eva.ask("GET", "", &[], None).1["accounts"], json!([]));
    }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_can_be_stopped_and_a_new_one_takes_its_place() {
    with(|eva| {
        let first = eva.begin(json!({}));
        let second = eva.begin(json!({}));
        let path = |begun: &Value| format!("/sign-in/{}", begun["id"].as_str().unwrap());
        assert_eq!(eva.ask("GET", &path(&first), &[], None).0, 400, "nobody waits for the first one");
        assert_eq!(eva.ask("DELETE", &path(&second), &[], None).0, 200);
        assert_eq!(eva.ask("GET", &path(&second), &[], None).0, 400);
        assert_eq!(eva.ask("GET", "", &[], None).1["accounts"], json!([]));
        assert!(eva.provider.requests().is_empty(), "no code went anywhere");
    }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_browser_finishes_only_its_own_chatgpt_sign_in_once() {
    with(|eva| {
        let start = eva.begin(json!({}));
        assert_eq!(start["paste_return"], true);
        let q = provider::query(start["open"].as_str().unwrap());
        let endpoint = format!("/sign-in/{}/return", start["id"].as_str().unwrap());
        let post = |link: &str| eva.ask("POST", &endpoint, &[], Some(json!({"link":link})));
        let back = &q["redirect_uri"];
        let link = format!("{back}?state={}&code=c.{}&client_id=oaiapp_demo", q["state"], q["nonce"]);
        for bad in [
            link.replace(back, "http://example.com/auth/callback"),
            link.replace(back, &format!("{back}/..//auth/callback")),
            link.replace(&q["state"], "another"),
            format!("{link}&%73tate=two"),
            format!("{link}&code=two"),
            format!("{link}#fragment"),
            format!("{link}&iss=https://example.com"),
            format!("{link}&access_token=extra"),
        ] {
            let (status, error) = post(&bad);
            assert_eq!(status, 400);
            assert!(!error.to_string().contains(&q["nonce"]));
        }
        assert!(eva.provider.requests().is_empty());
        assert_eq!(post(&link), (200, json!({"waiting":true})));
        assert_eq!(post(&link).0, 400);
        let signed = eva.end(&start);
        assert_eq!(signed["account"]["ready"], true, "{signed}");
        assert!(!signed.to_string().contains(&q["nonce"]));
        let other = eva.begin(json!({}));
        let path = format!("/sign-in/{}", other["id"].as_str().unwrap());
        assert_eq!(eva.ask("DELETE", &path, &[], None).0, 200);
        assert_eq!(eva.ask("POST", &format!("{path}/return"), &[], Some(json!({"link":link}))).0, 400);
    }).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_on_another_computer_hears_how_its_browser_gets_there() {
    with(|eva| {
        let base = eva.base.clone();
        let here = [("Origin", base.as_str()), ("Sec-Fetch-Site", "same-origin")];
        let (_, near) = eva.ask("POST", "/sign-in", &here, Some(json!({})));
        assert_eq!(near["elsewhere"], Value::Null, "{near}");
        let far = eva.begin(json!({}));
        let port = far["port"].as_u64().unwrap();
        assert!(far["elsewhere"].as_str().unwrap().contains(&format!("ssh -L {port}:127.0.0.1:{port}")), "{far}");
        for body in [json!({"account": "vp_other"}), json!({"address": "https://example.com"})] {
            assert!(eva.ask_any("/sign-in", body) >= 400);
        }
    }).await;
}

impl Eva {
    /// The status only: a body that nobody can read is refused before Eva's own answer.
    fn ask_any(&self, path: &str, body: Value) -> u16 {
        let request = ureq::post(&format!("{}/api/local/chatgpt{path}", self.base)).set("Authorization", "Bearer t0k");
        match request.send_json(body) {
            Ok(answer) | Err(ureq::Error::Status(_, answer)) => answer.status(),
            Err(error) => panic!("{error}"),
        }
    }
}
