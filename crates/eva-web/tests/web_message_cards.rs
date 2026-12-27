//! Keys in a typed message, and the cards a tool puts under an answer in Chat and in Work.
#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::PreviewServer;

fn check(script: &str, task: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let script = format!(
        "(async () => {{\nconst table = {};\n{}\n{script}\nreturn \"ok\";\n}})()",
        include_str!("fixtures/typed-keys.json"),
        include_str!("fixtures/message-cards-common.js"),
    );
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true)] {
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
                "Settings",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session.eval_promise(&script, deadline, task);
        handle.stop();
        assert_eq!(result.unwrap(), serde_json::json!("ok"), "{task} at {width}x{height}");
    }
}

#[test]
fn a_typed_key_leaves_the_page_only_for_the_vault_of_eva() {
    check(include_str!("fixtures/typed-keys.js"), "typed keys");
}

#[test]
fn the_connect_card_has_the_key_of_the_message_in_chat_and_in_work() {
    check(include_str!("fixtures/connect-with-key.js"), "connect card with a key");
}

#[test]
fn a_work_session_lists_its_apps_and_changes_a_refused_key() {
    check(include_str!("fixtures/session-apps.js"), "apps of a session");
}

#[test]
fn a_skill_from_the_hubs_is_added_with_one_press_and_never_with_a_serious_finding() {
    check(include_str!("fixtures/find-skill-card.js"), "find skill card");
}
