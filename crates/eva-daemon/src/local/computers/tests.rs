use super::super::RealLocalProvider;
use super::*;
use crate::config::EvaConfig;
use crate::db::EvaDb;
use axum::body::to_bytes;

const SECRET: &str = "correct horse battery";

fn state(dir: &std::path::Path) -> LocalState {
    let cfg = Arc::new(EvaConfig::default());
    let provider = Arc::new(RealLocalProvider::with_data_dir(cfg.clone(), dir.into()));
    LocalState { cfg, provider, db: Some(EvaDb::open(dir.join("eva.db")).unwrap()) }
}

fn browser() -> HeaderMap {
    [("host", "127.0.0.1:4310"), ("origin", "http://127.0.0.1:4310"), ("sec-fetch-site", "same-origin")]
        .into_iter().map(|(k, v)| (k.parse().unwrap(), v.parse().unwrap())).collect()
}

fn local() -> Peer {
    Some(Extension(ConnectInfo("127.0.0.1:5000".parse().unwrap())))
}

/// Eva signs in to one computer at a time, and the tests run side by side.
static TURN: Mutex<()> = Mutex::const_new(());

async fn said(answer: Response) -> (StatusCode, String) {
    let status = answer.status();
    let body = to_bytes(answer.into_body(), 64 * 1024).await.unwrap();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn a_password_is_only_taken_from_a_browser_on_this_computer() {
    let _turn = TURN.lock().await;
    let home = tempfile::tempdir().unwrap();
    let state = state(home.path());
    // The address would be refused, so nothing here starts ssh.
    let body = || Bytes::from(json!({"address": "", "password": SECRET}).to_string());
    let from = |change: fn(&mut HeaderMap)| {
        let mut headers = browser();
        change(&mut headers);
        headers
    };
    let elsewhere: Vec<(Peer, HeaderMap)> = vec![
        (None, browser()),
        (Some(Extension(ConnectInfo("192.0.2.4:5000".parse().unwrap()))), browser()),
        (local(), HeaderMap::new()),
        (local(), from(|h| { h.insert("host", "eva.example.com".parse().unwrap()); })),
        (local(), from(|h| { h.insert("origin", "https://example.com".parse().unwrap()); })),
        (local(), from(|h| { h.insert("x-forwarded-for", "192.0.2.4".parse().unwrap()); })),
        (local(), from(|h| { h.insert("sec-fetch-site", "cross-site".parse().unwrap()); })),
        (local(), from(|h| { h.insert("sec-ch-ua-mobile", "?1".parse().unwrap()); })),
    ];
    for (peer, headers) in elsewhere {
        let (status, text) = said(connect(State(state.clone()), peer.clone(), headers.clone(), body()).await).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{headers:?}");
        assert!(text.contains(ELSEWHERE));
        let gone = Bytes::from(json!({"target": "gpu-box"}).to_string());
        for answer in [
            look(State(state.clone()), peer.clone(), headers.clone()).await,
            together(State(state.clone()), peer.clone(), headers.clone(), Bytes::from_static(b"{}")).await,
            remove(State(state.clone()), peer, headers, gone).await,
        ] {
            assert_eq!(answer.status(), StatusCode::FORBIDDEN);
        }
    }
    let (status, text) = said(connect(State(state.clone()), local(), browser(), body()).await).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(text.contains("Write the address of the computer"));
}

#[tokio::test]
async fn a_refusal_never_repeats_what_was_typed() {
    let _turn = TURN.lock().await;
    let home = tempfile::tempdir().unwrap();
    let state = state(home.path());
    for body in [
        json!({"address": "gpu box", "password": SECRET}),
        json!({"address": format!("ssh://mila:{SECRET}@gpu-box")}),
        json!({"address": "gpu-box", "password": [SECRET]}),
        json!({"address": "gpu-box", SECRET: true}),
        json!(SECRET),
    ] {
        let (status, text) = said(connect(State(state.clone()), local(), browser(), Bytes::from(body.to_string())).await).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!text.contains("horse"), "{text}");
    }
    let log = format!("{:?}", state.db.unwrap().list_audit(50).unwrap());
    assert!(!log.contains("horse"), "{log}");
}

#[tokio::test]
async fn a_computer_gets_another_name_and_is_removed() {
    let home = tempfile::tempdir().unwrap();
    let state = state(home.path());
    state.provider.add_machine("gpu-box", "mila@192.0.2.10").unwrap();
    let send = |body: serde_json::Value| Bytes::from(body.to_string());
    let name = send(json!({"target": "mila@192.0.2.10", "name": "attic"}));
    assert_eq!(rename(State(state.clone()), local(), browser(), name).await.status(), StatusCode::OK);
    assert_eq!(state.provider.machines(false).machines[0].name, "attic");
    let (_, text) = said(remove(State(state.clone()), local(), browser(), send(json!({"target": "mila@192.0.2.10"}))).await).await;
    assert_eq!(text, r#"{"note":null,"ok":true}"#);
    assert!(state.provider.machines(false).machines.is_empty());
    let again = send(json!({"target": "mila@192.0.2.10"}));
    assert_eq!(remove(State(state.clone()), local(), browser(), again).await.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn computers_are_connected_only_after_a_yes_to_the_list_that_was_shown() {
    let _turn = TURN.lock().await;
    let home = tempfile::tempdir().unwrap();
    let state = state(home.path());
    let ask = |body: serde_json::Value| together(State(state.clone()), local(), browser(), Bytes::from(body.to_string()));
    let changed = |(status, text): (StatusCode, String)| {
        assert_eq!(status, StatusCode::CONFLICT, "{text}");
        assert!(text.contains(r#""code":"changed""#), "{text}");
    };
    changed(said(ask(json!({"stamp": "never shown"})).await).await);
    // Nothing is saved here, so nobody is asked and nothing is missing.
    let (status, text) = said(ask(json!({})).await).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let plan: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(plan["links"], json!([]));
    assert_eq!(plan["means"], json!(Plan::MEANS));
    assert_eq!(plan["here"], plan["computers"][0]["name"]);
    // The yes counts once, and only for that list.
    let (status, text) = said(ask(json!({"stamp": plan["stamp"]})).await).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    changed(said(ask(json!({"stamp": plan["stamp"]})).await).await);
    let log = format!("{:?}", state.db.as_ref().unwrap().list_audit(50).unwrap());
    assert_eq!(log.matches("computers_connected").count(), 1, "{log}");
}
