#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::{PreviewScenario, PreviewServer};
use std::time::Instant;

#[test]
fn tools_refresh_readiness_and_open_image_settings_without_writes() {
    check_plugins(include_str!("fixtures/tools-home.js"), PreviewScenario::NothingSetUp);
}

#[test]
fn tools_guide_previews_the_terminal_batteries_without_installing() {
    // Keep the full workspace list and Balanced in sync without starting Eva,
    // running a setup check or relying on what happens to be installed here.
    let source = include_str!("../../eva-cli/src/batteries.rs");
    let entries = |start: &str| source.split_once(start).unwrap().1.split_once("];").unwrap().0;
    let all: Vec<_> = entries("const ALL:")
        .lines()
        .filter_map(|line| line.trim().strip_prefix("(\""))
        .map(|line| {
            let mut fields = line.split('"');
            [fields.next().unwrap(), fields.nth(1).unwrap()]
        })
        .collect();
    let balanced: Vec<_> = entries("const BALANCED_IDS:")
        .split('"')
        .skip(1)
        .step_by(2)
        .collect();
    assert!(!all.is_empty() && !balanced.is_empty());
    let expected = serde_json::json!({"all":all,"balanced":balanced});
    let script = include_str!("fixtures/tools-guide.js")
        .replace("EXPECTED_BATTERIES", &expected.to_string());
    check_plugins(&script, PreviewScenario::NothingSetUp);
}

#[test]
fn tools_adds_only_visible_eligible_native_connections_after_a_press() {
    check_plugins(include_str!("fixtures/tools-native.js"), PreviewScenario::NothingSetUp);
}

#[test]
fn settings_tools_and_chat_open_the_same_connectors() {
    check_plugins(include_str!("fixtures/connectors.js"), PreviewScenario::Default);
}

#[test]
fn accounts_explain_registration_and_check_only_after_selection() {
    check_plugins(include_str!("fixtures/account-hub.js"), PreviewScenario::NothingSetUp);
}

#[test]
fn the_catalogue_connects_an_app_and_a_project_only_with_a_press() {
    check_plugins(
        include_str!("fixtures/plugin-catalogue.js"),
        PreviewScenario::NothingSetUp,
    );
}

#[test]
fn mcp_edits_bind_the_reviewed_server_and_keep_argument_boundaries() {
    check_plugins(include_str!("fixtures/mcp-edit.js"), PreviewScenario::NothingSetUp);
}

#[test]
fn the_page_of_an_app_has_three_rows_and_saves_each_press() {
    check_plugins(
        include_str!("fixtures/app-page.js"),
        PreviewScenario::NothingSetUp,
    );
}

#[test]
fn the_question_of_an_app_names_it_and_never_lasts_for_deleting() {
    check_plugins(
        include_str!("fixtures/app-question.js"),
        PreviewScenario::NothingSetUp,
    );
}

#[test]
fn the_question_about_a_folder_has_two_answers_and_leaving_is_neither() {
    check_plugins(
        include_str!("fixtures/folder-question.js"),
        PreviewScenario::NothingSetUp,
    );
}

#[test]
fn my_chrome_is_added_unshared_and_stops_with_one_click() {
    check_plugins(
        include_str!("fixtures/my-chrome.js"),
        PreviewScenario::NothingSetUp,
    );
}

#[test]
fn an_app_of_the_catalogue_offers_a_sign_in_before_a_key() {
    check_plugins(
        include_str!("fixtures/plugin-sign-in.js"),
        PreviewScenario::NothingSetUp,
    );
}

#[test]
fn an_app_that_failed_says_why_with_the_button_that_helps() {
    check_plugins(
        include_str!("fixtures/plugin-trouble.js"),
        PreviewScenario::NothingSetUp,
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

fn check_plugins(script: &str, scenario: PreviewScenario) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("skipping headless browser test: no chromium/chrome found on PATH");
        return;
    };
    let script = &format!("{}\n{script}", include_str!("fixtures/message-box-common.js"));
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
