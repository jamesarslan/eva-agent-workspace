//! Unfinished forms survive a visit to another page, a dismissed dialog and a reload.
#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::PreviewServer;

/// Runs `script` in the page. With `after_reload`, reloads the page and runs that next.
fn check_drafts(script: &str, after_reload: Option<&str>, task: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let body = |script: &str| {
        let common = concat!(include_str!("fixtures/message-box-common.js"), "\n", include_str!("fixtures/drafts-common.js"));
        format!("(async () => {{\n{common}\n{script}\n}})()")
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    for (width, height, dark) in [(1440, 900, false), (390, 844, true)] {
        let at = format!("{task} at {width}x{height}");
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
        let mut result = session.eval_promise(&body(script), deadline, &at);
        if let (Ok(_), Some(next)) = (&result, after_reload) {
            session
                .eval_promise("window.beforeReload = true; setTimeout(() => location.reload(), 0); true", deadline, &at)
                .unwrap();
            session
                .wait_for_expression(
                    "!window.beforeReload && !!document.querySelector('#main-content > *') && !document.querySelector('#eva-launch')",
                    "the reloaded page",
                    width,
                    height,
                    dark,
                    deadline,
                    DEFAULT_STATE_WAIT_TIMEOUT,
                )
                .unwrap();
            result = session.eval_promise(&body(next), deadline, &at);
        }
        handle.stop();
        assert_eq!(result.unwrap(), serde_json::json!("ok"), "{at}");
    }
}

#[test]
fn agent_editor_survives_other_pages_dismissal_and_a_reload_without_storing_secrets() {
    check_drafts(
        include_str!("fixtures/drafts-agent.js"),
        Some(include_str!("fixtures/drafts-agent-reload.js")),
        "agent editor draft",
    );
}

#[test]
fn launchers_and_plans_survive_other_pages_without_restoring_a_grant() {
    check_drafts(
        include_str!("fixtures/drafts-work.js"),
        Some(include_str!("fixtures/drafts-work-reload.js")),
        "Work drafts",
    );
}

#[test]
fn smaller_forms_and_page_filters_wait_for_the_person_to_come_back() {
    check_drafts(include_str!("fixtures/drafts-forms.js"), None, "smaller drafts");
}
