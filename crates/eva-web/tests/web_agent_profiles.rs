#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

#[test]
fn agent_profiles_use_native_sign_ins_and_cancel_on_leave() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping agent sign-in browser test: no headless browser installed");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (375, 740, true)] {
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
                "Settings before visiting Models",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session
            .eval_promise(
                include_str!("fixtures/agent-profiles.js"),
                deadline,
                "agent profiles on Models",
            )
            .unwrap();
        handle.stop();
        assert_eq!(
            result,
            serde_json::json!("ok"),
            "profiles at {width}x{height}"
        );
    }
}
