//! Chats and sessions on another computer: read, written to, answered and stopped from this page, and the
//! setting of an agent that lets it do the same.
#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT, DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

/// A fixture on a wide page and on a phone. It answers with everything that was wrong.
fn on_both(script: &str, task: &str, phone: u32) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1360, 860, false), (phone, 844, true)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{}/#/settings", handle.addr());
        session
            .open_and_wait(&url, width, height, dark, "!!document.querySelector('#settings-setup-panel')", "settings", DEFAULT_STATE_WAIT_TIMEOUT)
            .unwrap();
        let problems = session.eval_promise(script, deadline, task).unwrap();
        assert_eq!(problems, serde_json::json!([]), "{task} at {width}x{height}");
    }
}

#[test]
fn a_chat_and_a_session_on_another_computer_are_opened_written_to_answered_and_stopped() {
    on_both(include_str!("fixtures/other-session.js"), "a session on another computer", 390);
}

#[test]
fn a_connected_computer_supplies_its_own_models_for_chat_and_work() {
    on_both(include_str!("fixtures/other-models.js"), "models on another computer", 320);
}

/// Leaving before there is an answer, a computer that goes away and comes back, and two that swap
/// their names: a message arrives once and at its computer, and nobody is taken back to a page.
#[test]
fn a_message_to_another_computer_arrives_once_whatever_happens_meanwhile() {
    on_both(include_str!("fixtures/other-session-moves.js"), "a chat there while things go wrong", 390);
}
