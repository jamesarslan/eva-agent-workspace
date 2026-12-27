//! A chat of `eva` in a folder is read along on the page, and written in one place only.
#![forbid(unsafe_code)]

use eva_web::headless::{find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT, DEFAULT_STATE_WAIT_TIMEOUT};
use eva_web::preview::PreviewServer;

#[test]
fn a_chat_of_a_terminal_is_read_along_and_goes_on_here_once_it_is_closed_there() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping the chat of a terminal. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        let url = format!("http://{}/#/work", handle.addr());
        session.open_and_wait(&url, width, height, dark, "!!document.querySelector('[data-work-screen]')", "Work", DEFAULT_STATE_WAIT_TIMEOUT).unwrap();
        let problems = session.eval_promise(include_str!("fixtures/terminal-chat.js"), deadline, "chat of a terminal");
        handle.stop();
        assert_eq!(problems.unwrap(), serde_json::json!([]), "the chat of a terminal at {width}x{height}");
    }
}
