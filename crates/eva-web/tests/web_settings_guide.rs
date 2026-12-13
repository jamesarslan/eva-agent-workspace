#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewScenario, PreviewServer};
use std::time::Instant;

#[test]
fn settings_guide_reviews_in_english_and_swedish_without_a_model() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (320, 740, true)] {
        let handle =
            PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::NothingSetUp)
                .expect("bind loopback preview")
                .spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
        session
            .open_and_wait(
                &format!("http://{addr}/#/first-steps"),
                width,
                height,
                dark,
                "!!document.querySelector('#first-steps-ask-btn:disabled')",
                "first steps without a model",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .expect("open first steps");
        let issues = session
            .eval_promise(
                include_str!("fixtures/settings-guide.js"),
                deadline,
                "settings guide browser checks",
            )
            .expect("evaluate settings guide");
        handle.stop();
        assert_eq!(issues, serde_json::json!([]), "guide at {width}x{height}");
    }
}
