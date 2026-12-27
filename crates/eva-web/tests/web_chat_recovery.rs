#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

#[test]
fn chat_reviews_the_exact_question_and_recovers_without_resending() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark, query) in [
        (1280, 800, false, ""),
        (375, 740, true, ""),
        (1280, 800, false, "?profiles"),
        (375, 740, true, "?profiles"),
    ] {
        let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = server.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/{query}#/settings"),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-guide-open')",
                "settings before opening Chat",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session
            .eval_promise(
                include_str!("fixtures/chat-recovery.js"),
                deadline,
                "chat recovery and reviewed retry",
            )
            .unwrap();
        server.stop();
        assert_eq!(
            result,
            serde_json::json!("ok"),
            "recovery at {width}x{height} {query}"
        );
    }
}

#[test]
fn a_broken_connection_brings_the_running_answer_back_or_goes_on_with_one_press() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    let server = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    let addr = server.addr();
    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    let ready = "!!document.querySelector('#settings-guide-open')";
    let page = format!("http://{addr}/#/settings");
    session.open_and_wait(&page, 1280, 800, false, ready, "settings before opening Chat", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
    let script = include_str!("fixtures/chat-cut-off.js");
    let result = session.eval_promise(script, deadline, "an answer that was cut off").unwrap();
    server.stop();
    assert_eq!(result, serde_json::json!("ok"));
}
