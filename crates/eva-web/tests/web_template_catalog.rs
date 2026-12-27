#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, CdpSession, DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

#[test]
fn template_catalog_search_preview_and_draft_protection() {
    check_catalog(include_str!("fixtures/template-catalog.js"));
}

#[test]
fn personal_templates_manage_previews_and_preserve_local_drafts() {
    check_catalog(include_str!("fixtures/personal-templates.js"));
}

fn check_catalog(script: &'static str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping template catalog checks because no test browser is installed");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).unwrap();
    let script = &format!("{}\n{script}", include_str!("fixtures/message-box-common.js"));
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 640, false)] {
        let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
        session
            .open_and_wait(
                &format!("http://{}/#/settings", handle.addr()),
                width,
                height,
                dark,
                "!!document.querySelector('#settings-level-panel')",
                "Settings before Templates",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let issues = session
            .eval_promise(script, deadline, "template search and draft handoff")
            .unwrap();
        handle.stop();
        assert_eq!(issues, serde_json::json!([]), "catalog at {width}x{height}");
    }
}
