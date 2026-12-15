#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

fn in_browser(route: &str, ready: &str, task: &str, script: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    let addr = handle.addr();
    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 740, false)] {
        session
            .open_and_wait(
                &format!("http://{addr}/#/{route}"),
                width,
                height,
                dark,
                ready,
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
    handle.stop();
}

#[test]
fn watch_resources_follow_verified_sessions_filters_and_project_changes() {
    in_browser(
        "watch-factory?demo=1",
        "!!document.querySelector('.watch-view .wf-row')",
        "Watch resource readings",
        include_str!("fixtures/watch-resources.js"),
    );
}

#[test]
fn history_search_and_keyboard_navigation_require_an_explicit_folder_and_selection() {
    in_browser(
        "sessions",
        "!!document.querySelector('.sessions-view .session-row')",
        "Session history",
        include_str!("fixtures/session-history.js"),
    );
}
