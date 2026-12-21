#![forbid(unsafe_code)]

use eva_web::headless::{
    find_headless_browser, wait_for_http_ready, CdpSession, DEFAULT_SERVER_READY_TIMEOUT,
    DEFAULT_STATE_WAIT_TIMEOUT,
};
use eva_web::preview::PreviewServer;

fn check_viewports(script: &str, task: &str) {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping {task}. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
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
fn native_chat_shows_access_preserves_shortcuts_and_reviews_the_chosen_omp_model() {
    check_viewports(include_str!("fixtures/chat-native-work.js"), "Native modes and Work review");
}

#[test]
fn work_launcher_keeps_a_draft_while_loading_and_sends_a_session_only_override() {
    check_viewports(include_str!("fixtures/work-session-primary.js"), "Work session override");
}

#[test]
fn local_models_connect_download_start_and_stop_in_place() {
    check_viewports(include_str!("fixtures/local-models.js"), "local models");
}

#[test]
fn model_search_does_not_wait_for_slow_route_checks_or_lose_the_selection() {
    check_viewports(include_str!("fixtures/model-library-slow.js"), "Progressive model search");
}

#[test]
fn library_hands_off_exact_models_and_reviews_portable_presets() {
    check_viewports(include_str!("fixtures/model-library.js"), "model library");
}

#[test]
fn agent_setup_is_host_specific_and_rechecks_without_running_an_installer() {
    check_viewports(include_str!("fixtures/agent-setup.js"), "optional agent guides");
}

#[test]
fn freehand_tools_are_scoped_to_the_current_host_and_click_and_ignore_late_installs() {
    check_viewports(include_str!("fixtures/freehand-tools.js"), "FreeHand tools");
}

#[test]
fn offline_trial_chat_checks_only_the_selected_folder_and_discards_late_results() {
    check_viewports(include_str!("fixtures/trial-chat.js"), "offline trial practice");
}

#[test]
fn missing_native_model_keeps_chat_and_work_drafts_without_starting_or_sending() {
    check_viewports(include_str!("fixtures/native-start.js"), "Native model setup and return");
}

#[test]
fn fresh_chats_follow_assistant_engines_and_only_matching_accounts() {
    check_viewports(
        include_str!("fixtures/assistant-engines.js"),
        "assistant-specific chat defaults",
    );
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
fn pi_named_subscriptions_bind_the_provider_device_page_model_and_chat_only_access() {
    check_viewports(
        include_str!("fixtures/pi-subscriptions.js"),
        "Pi subscription profiles",
    );
}

#[test]
fn first_project_preserves_the_shared_model_and_isolates_paired_folder_notes() {
    check_viewports(include_str!("fixtures/first-project.js"), "first project");
}

#[test]
fn hands_free_omp_work_is_one_launch_with_a_visible_stop_and_no_machine_change() {
    check_viewports(
        include_str!("fixtures/work-once.js"),
        "hands-free Work",
    );
}

#[test]
fn native_skills_servers_and_work_folder_tool_lists_are_explicit() {
    check_viewports(include_str!("fixtures/tool-selection.js"), "chat and folder tools");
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
fn saved_account_models_are_scoped_by_source_and_leave_defaults_unchanged() {
    check_viewports(
        include_str!("fixtures/account-models.js"),
        "add models to an existing account",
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
fn chat_tool_approvals_show_scope_and_reset_individually_or_on_project_move() {
    check_viewports(include_str!("fixtures/chat-tool-approvals.js"), "chat tool approvals");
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
fn openrouter_examples_choose_named_models_and_cancel_returns_to_public_fields() {
    check_viewports(
        include_str!("fixtures/openrouter-preview.js"),
        "OpenRouter examples and review cancellation",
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
fn plugin_preview_collects_only_example_names_and_explicit_permissions() {
    check_viewports(
        include_str!("fixtures/plugin-examples.js"),
        "plugin example accounts",
    );
}

#[test]
fn preview_account_picker_uses_examples_without_login_links_codes_or_commands() {
    check_viewports(
        include_str!("fixtures/provider-preview.js"),
        "offline preview sign-ins",
    );
}

#[test]
fn provider_sign_ins_start_directly_check_installation_and_keep_chat_drafts() {
    check_viewports(
        include_str!("fixtures/provider-signins.js"),
        "named provider sign-ins",
    );
}

#[test]
fn hosted_api_service_switches_clear_private_model_and_billing_choices() {
    check_viewports(
        include_str!("fixtures/hosted-api.js"),
        "hosted API accounts",
    );
}

#[test]
fn compatible_provider_shortcut_isolated_from_manual_server_input() {
    check_viewports(
        include_str!("fixtures/compatible-provider.js"),
        "Grok and DeepSeek API providers",
    );
}

#[test]
fn managed_browser_selection_matches_one_account_and_checks_current_state() {
    check_viewports(
        include_str!("fixtures/browser-choice.js"),
        "browser selection",
    );
}

#[test]
fn vendor_tool_matrix_preserves_grants_and_limits_each_chat_to_its_project() {
    check_viewports(include_str!("fixtures/vendor-tools.js"), "vendor tool review");
}

#[test]
fn first_folder_opens_before_diagnostics_and_never_uses_an_unreviewed_destination() {
    check_viewports(include_str!("fixtures/first-folder.js"), "first folder");
}

#[test]
fn memory_folder_review_applies_only_on_the_paired_project_and_keeps_local_drafts() {
    check_viewports(include_str!("fixtures/memory-remote.js"), "paired folder memory");
}

#[test]
fn first_plugin_connections_require_review_and_preserve_unselected_accounts() {
    check_viewports(include_str!("fixtures/plugin-start.js"), "first plugin connections");
}

#[test]
fn chat_composer_keeps_every_menu_visible_and_the_draft_intact() {
    check_viewports(include_str!("fixtures/chat-compact.js"), "chat menus");
}

#[test]
fn chat_batches_streamed_text_and_preserves_the_reading_position() {
    check_viewports(include_str!("fixtures/chat-stream-burst.js"), "streamed reply and jump to latest");
}

#[test]
fn late_chat_or_folder_response_cannot_overwrite_a_different_form() {
    check_viewports(include_str!("fixtures/dialog-lifetime.js"), "folder dialog race");
}

#[test]
fn unsent_chats_keep_separate_projects_accounts_and_in_memory_drafts() {
    check_viewports(include_str!("fixtures/chat-draft-folders.js"), "project drafts");
}

#[test]
fn send_and_work_wait_for_the_selected_chat_project_to_finish_saving() {
    check_viewports(include_str!("fixtures/chat-project-moves.js"), "pending project switch");
}

#[test]
fn task_lists_pin_review_recover_progress_and_stop_only_the_shown_list() {
    check_viewports(include_str!("fixtures/factory-batch.js"), "factory task lists");
}

#[test]
fn routing_ux_polish_models_chat_and_work_launcher() {
    check_viewports(
        include_str!("fixtures/routing-ux-polish.js"),
        "routing ux polish across models chat and work",
    );
}

#[test]
fn agent_workspace_preserves_permissions_skills_and_model_order() {
    check_viewports(include_str!("fixtures/agent-workspaces.js"), "Agent project and model settings");
}

#[test]
fn work_plans_match_only_local_choices_and_reuse_launch_tickets() {
    check_viewports(include_str!("fixtures/work-planner.js"), "Review and retry portable Work plans");
}

#[test]
fn agent_studio_browses_local_pages_without_starting_external_actions() {
    check_viewports(include_str!("fixtures/agent-studio.js"), "Local agent workspace pages");
}
