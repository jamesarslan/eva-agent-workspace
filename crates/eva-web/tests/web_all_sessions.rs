#![forbid(unsafe_code)]
//! The earlier sessions of every folder: the list that other pages use too, and the page.

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

#[test]
fn earlier_sessions_of_every_folder_are_searched_read_and_continued_only_when_nobody_has_them_open() {
    let task = "Sessions of every folder";
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    let url = format!("http://{}/#/sessions", handle.addr());
    wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 740, false)] {
        let ready = "!!document.querySelector('.sessions-view .session-row')";
        session.open_and_wait(&url, width, height, dark, ready, task, DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let result = session.eval_promise(include_str!("fixtures/all-sessions.js"), deadline, task).unwrap();
        assert_eq!(result, serde_json::json!("ok"), "{task} at {width}x{height}");
    }
    handle.stop();
}
