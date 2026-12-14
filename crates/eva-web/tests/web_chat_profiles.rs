#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

#[test]
fn first_chat_chooses_a_checked_account_without_posting_or_covering_the_list() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping first Chat account test. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 640, false)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/settings"),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-guide-open')",
                "Settings before visiting Chat",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session
            .eval_promise(
                include_str!("fixtures/chat-first-account.js"),
                deadline,
                "first Chat account",
            )
            .unwrap();
        handle.stop();
        assert_eq!(
            result,
            serde_json::json!("ok"),
            "First Chat at {width}x{height}"
        );
    }
}

#[test]
fn chat_profile_switches_require_review_and_never_resend_on_another_route() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping Chat profile test: no headless browser installed");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 640, false)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/settings"),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-guide-open')",
                "Settings before visiting Chat",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session
            .eval_promise(
                include_str!("fixtures/chat-profiles.js"),
                deadline,
                "reviewed Chat account switches",
            )
            .unwrap();
        handle.stop();
        assert_eq!(result, serde_json::json!("ok"), "Chat at {width}x{height}");
    }
}
