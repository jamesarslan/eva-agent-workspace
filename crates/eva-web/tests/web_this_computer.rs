//! The permissions of Eva's computer, in the first steps and in Settings.
#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT, DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

#[test]
fn permissions_say_their_state_and_ask_only_from_this_computer() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping the permission page. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1360, 860, false), (390, 844, true)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{}/#/settings", handle.addr());
        session
            .open_and_wait(&url, width, height, dark, "!!document.querySelector('#settings-setup-panel')", "settings", DEFAULT_STATE_WAIT_TIMEOUT)
            .unwrap();
        let problems = session.eval_promise(include_str!("fixtures/this-computer.js"), deadline, "permissions").unwrap();
        assert_eq!(problems, serde_json::json!([]), "permissions at {width}x{height}");
    }
}
