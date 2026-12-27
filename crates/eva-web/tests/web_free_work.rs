//! "Work freely" between two computers, on the page Computers.
#![forbid(unsafe_code)]

use eva_web::headless::{find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT, DEFAULT_STATE_WAIT_TIMEOUT};
use eva_web::preview::PreviewServer;

#[test]
fn free_work_takes_one_press_and_one_yes_for_each_computer() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping free work. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 640, false)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{}/#/settings", handle.addr());
        session.open_and_wait(&url, width, height, dark, "!!document.querySelector('#settings-guide-open')", "Settings", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let result = session.eval_promise(include_str!("fixtures/free-work.js"), deadline, "free work");
        handle.stop();
        assert_eq!(result.unwrap(), serde_json::json!("ok"), "free work at {width}x{height}");
    }
}
