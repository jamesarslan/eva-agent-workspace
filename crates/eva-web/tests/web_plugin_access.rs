#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewScenario, PreviewServer};
use std::time::Instant;

#[test]
fn plugin_access_reviews_agents_and_omp_grants_without_automatic_sharing() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (320, 740, true)] {
        let handle =
            PreviewServer::bind_with_scenario("127.0.0.1:0", PreviewScenario::NothingSetUp)
                .unwrap()
                .spawn();
        let addr = handle.addr();
        wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).unwrap();
        session
            .open_and_wait(
                &format!("http://{addr}/#/settings"),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-guide-open')",
                "settings before Plugins",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let issues = session
            .eval_promise(
                include_str!("fixtures/plugin-access.js"),
                deadline,
                "plugin access and setup",
            )
            .unwrap();
        handle.stop();
        assert_eq!(issues, serde_json::json!([]), "plugins at {width}x{height}");
    }
}
