#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewScenario, PreviewServer};
use std::time::Instant;

#[test]
fn plugin_access_reviews_agents_and_omp_grants_without_automatic_sharing() {
    check_plugins(
        include_str!("fixtures/plugin-access.js"),
        PreviewScenario::NothingSetUp,
    );
}

#[test]
fn undoing_chat_tool_choices_restores_automatic_approvals() {
    check_plugins(
        include_str!("fixtures/plugin-sharing-undo.js"),
        PreviewScenario::Default,
    );
}

#[test]
fn desktop_review_stays_local_and_requires_explicit_actions() {
    check_plugins(
        include_str!("fixtures/desktop-review.js"),
        PreviewScenario::Default,
    );
}

#[test]
fn desktop_native_offer_is_local_for_one_turn_with_two_explicit_reviews() {
    check_plugins(
        include_str!("fixtures/desktop-native.js"),
        PreviewScenario::Default,
    );
}

fn check_plugins(script: &'static str, scenario: PreviewScenario) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (320, 740, true)] {
        let handle = PreviewServer::bind_with_scenario("127.0.0.1:0", scenario)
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
            .eval_promise(script, deadline, "plugin access and setup")
            .unwrap();
        handle.stop();
        assert_eq!(issues, serde_json::json!([]), "plugins at {width}x{height}");
    }
}
