#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT, HEADLESS_TEST_TIMEOUT,
};
use eva_web::preview::PreviewServer;
use std::time::Instant;

fn check_viewports(script: &str, task: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let deadline = Instant::now() + HEADLESS_TEST_TIMEOUT;
    let mut session = CdpSession::launch(browser, deadline).expect("launch isolated browser");
    for (width, height, dark) in [(1280, 800, false), (390, 844, true), (320, 640, false)] {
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
                "Settings before visiting Chat",
                DEFAULT_STATE_WAIT_TIMEOUT,
            )
            .unwrap();
        let result = session.eval_promise(script, deadline, task);
        handle.stop();
        assert_eq!(
            result.unwrap(),
            serde_json::json!("ok"),
            "{task} at {width}x{height}"
        );
    }
}

#[test]
fn unavailable_chat_agents_keep_the_saved_choice_without_sending_or_switching() {
    check_viewports(
        include_str!("fixtures/unavailable-chat.js"),
        "unavailable Chat agent",
    );
}

#[test]
fn first_chat_chooses_a_checked_account_without_posting_or_covering_the_list() {
    check_viewports(
        include_str!("fixtures/chat-first-account.js"),
        "first Chat account",
    );
}

#[test]
fn chat_profile_switches_require_review_and_never_resend_on_another_route() {
    check_viewports(
        include_str!("fixtures/chat-profiles.js"),
        "reviewed Chat account switches",
    );
}

#[test]
fn first_project_preserves_the_shared_model_and_isolates_paired_folder_notes() {
    check_viewports(include_str!("fixtures/first-project.js"), "first project");
}

#[test]
fn work_tools_require_project_and_account_then_reset_on_scope_changes() {
    check_viewports(
        include_str!("fixtures/work-tools.js"),
        "Work plugin permissions",
    );
}

#[test]
fn pins_and_folders_follow_the_current_chat_filter_without_duplicates() {
    check_viewports(
        include_str!("fixtures/chat-history.js"),
        "chat history filters",
    );
}

#[test]
fn switch_shared_model_defaults_then_remove_only_the_reviewed_connection() {
    check_viewports(
        include_str!("fixtures/shared-accounts.js"),
        "switch shared model defaults",
    );
}

#[test]
fn chat_plugin_limits_follow_just_one_thread_and_only_narrow_saved_permissions() {
    check_viewports(
        include_str!("fixtures/chat-plugin-scope.js"),
        "thread plugin choices",
    );
}

#[test]
fn memory_grouping_keeps_drafts_pages_and_late_responses_in_the_selected_folder() {
    check_viewports(
        include_str!("fixtures/memory-grouping.js"),
        "folder memory grouping",
    );
}

#[test]
fn openrouter_approval_uses_one_local_return_or_an_explicit_headless_code() {
    check_viewports(
        include_str!("fixtures/openrouter-return.js"),
        "OpenRouter return",
    );
}

#[test]
fn listing_a_provider_plugin_never_implies_a_successful_sign_in() {
    check_viewports(
        include_str!("fixtures/server-login.js"),
        "plugin sign-in status",
    );
}

#[test]
fn firecrawl_local_install_checks_the_host_and_leaves_sharing_off() {
    check_viewports(
        include_str!("fixtures/firecrawl-local.js"),
        "Firecrawl Local",
    );
}

#[test]
fn compatible_provider_shortcut_isolated_from_manual_server_input() {
    check_viewports(
        include_str!("fixtures/compatible-provider.js"),
        "Grok API provider",
    );
}

#[test]
fn managed_browser_selection_matches_one_account_and_checks_current_state() {
    check_viewports(
        include_str!("fixtures/browser-choice.js"),
        "browser selection",
    );
}
