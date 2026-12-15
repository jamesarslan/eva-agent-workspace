#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewHandle, PreviewServer};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

fn preview() -> PreviewHandle {
    let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    wait_for_http_ready(server.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).unwrap();
    server
}

#[test]
fn preview_messaging_is_read_only_without_private_fields() {
    let server = preview();
    let request = |method, body: &str, status: &str| {
        let mut socket = TcpStream::connect(server.addr()).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(socket, "{method} /api/local/channels HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", server.addr(), body.len()).unwrap();
        let mut raw = String::new();
        socket.read_to_string(&mut raw).unwrap();
        let (headers, text) = raw.split_once("\r\n\r\n").unwrap();
        assert_eq!(headers.split_whitespace().nth(1), Some(status));
        serde_json::from_str::<Value>(text).unwrap()
    };
    let report = request("GET", "", "200");
    assert_eq!(report["preview"], true);
    assert_eq!(report["can_connect"], false);
    assert_eq!(report["accounts"][0]["kind"], "telegram");
    assert_eq!(report["accounts"][1]["kind"], "whatsapp");
    for key in [
        "token",
        "app_secret",
        "pair_url",
        "owner_number",
        "webhook_url",
    ] {
        assert!(!report.to_string().contains(key));
    }
    let body = r#"{"action":"disconnect","id":"example-bot"}"#;
    assert!(request("POST", body, "405")["error"].is_string());
    assert_eq!(report, request("GET", "", "200"));
    server.stop();
}

fn in_settings(task: &str, script: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    let server = preview();
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 690, false)] {
        session
            .open_and_wait(
                &format!("http://{}/#/settings", server.addr()),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-cat-messaging')",
                task,
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session.eval_promise(script, deadline, task).unwrap();
        assert_eq!(
            result,
            serde_json::json!("ok"),
            "{task} at {width}x{height}"
        );
    }
    server.stop();
}

#[test]
fn messaging_preview_and_local_command_practice_never_change_accounts() {
    in_settings(
        "Messaging practice",
        include_str!("fixtures/messaging-preview.js"),
    );
}

#[test]
fn messaging_owner_forms_scope_and_verify_each_connection() {
    in_settings(
        "Messaging setup",
        include_str!("fixtures/messaging-owner.js"),
    );
}
