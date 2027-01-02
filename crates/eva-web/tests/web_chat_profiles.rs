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
    let script = &format!("{}\n{}\n{script}", include_str!("fixtures/message-box-common.js"), include_str!("fixtures/model-menu-common.js"));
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
fn native_presets_keep_saving_separate_from_switching_models() {
    check_viewports(include_str!("fixtures/native-presets.js"), "Native presets");
}

#[test]
fn native_preset_follows_automatic_chat_and_work_but_keeps_explicit_pins() {
    check_viewports(include_str!("fixtures/native-preset-routing.js"), "Native routing");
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
fn one_control_picks_model_and_effort_and_a_missing_sign_in_keeps_the_draft() {
    check_viewports(include_str!("fixtures/chat-model-picker.js"), "Chat model and effort");
}

#[test]
fn eva_native_works_on_a_goal_by_itself_and_folds_its_finished_steps() {
    check_viewports(include_str!("fixtures/work-persistent.js"), "Persistent in Work");
}

#[test]
fn the_level_is_a_slider_with_one_stop_for_each_level_of_the_model() {
    check_viewports(include_str!("fixtures/chat-level.js"), "The level of a model");
}

#[test]
fn openrouter_nitro_warns_and_chooses_only_the_selected_account() {
    check_viewports(include_str!("fixtures/openrouter-nitro.js"), "OpenRouter Nitro model search");
}

#[test]
fn checking_one_model_requires_review_and_keeps_the_default() {
    check_viewports(include_str!("fixtures/model-check.js"), "Check a model");
}

#[test]
fn image_models_keep_the_daily_limit_and_audiences_and_reject_stale_saves() {
    check_viewports(include_str!("fixtures/image-models.js"), "Image model settings");
}

#[test]
fn the_model_menu_searches_filters_and_works_from_the_keyboard() {
    check_viewports(include_str!("fixtures/model-menu.js"), "The menu of models");
}

#[test]
fn the_models_page_says_in_one_place_what_answers_and_what_takes_over() {
    check_viewports(include_str!("fixtures/model-takeover.js"), "What takes over");
}

#[test]
fn an_open_chat_without_an_answer_offers_the_default_with_one_press() {
    check_viewports(include_str!("fixtures/answer-with-default.js"), "Answer with the default");
}

#[test]
fn a_new_default_asks_once_who_answers_for_it_and_a_refused_key_stands_on_its_account() {
    check_viewports(include_str!("fixtures/takeover-question.js"), "Who answers for an account");
}

#[test]
fn saved_accounts_are_told_apart_and_take_an_effort_for_one_message() {
    check_viewports(include_str!("fixtures/chat-account-effort.js"), "Saved accounts in the Chat model list");
}

#[test]
fn a_new_chat_without_a_project_has_none_also_when_its_agent_usually_works_in_one() {
    check_viewports(include_str!("fixtures/chat-without-project.js"), "a new chat without a project");
}

#[test]
fn a_chat_that_named_no_model_goes_on_with_the_one_of_its_agent() {
    check_viewports(include_str!("fixtures/chat-agent-model.js"), "the model of the agent in an older chat");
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
fn omp_sessions_show_history_helpers_images_plans_and_commands() {
    check_viewports(include_str!("fixtures/work-omp.js"), "OMP session");
}

#[test]
fn work_shows_what_was_said_before_a_session_came_from_another_program() {
    check_viewports(include_str!("fixtures/work-before.js"), "turns from before Work");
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
fn saved_notices_show_once_and_a_late_one_reaches_the_open_chat() {
    check_viewports(include_str!("fixtures/chat-notices.js"), "notices in a saved chat");
}

#[test]
fn a_lesson_shows_under_the_answer_in_the_session_and_on_the_skills_page_and_can_be_undone() {
    check_viewports(include_str!("fixtures/own-skills.js"), "skills that Eva wrote herself");
}

#[test]
fn a_conversation_opens_at_its_newest_message_and_keeps_a_readers_place() {
    check_viewports(include_str!("fixtures/chat-opens-at-end.js"), "open a chat at its end");
}

#[test]
fn core_notes_undo_and_similar_notes_stay_the_owners_choice() {
    check_viewports(include_str!("fixtures/core-notes.js"), "core notes and similar notes");
}

#[test]
fn an_installed_skill_shows_changes_before_it_is_replaced_and_can_be_put_back() {
    check_viewports(include_str!("fixtures/skill-versions.js"), "skill versions");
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
fn models_first_screen_shows_accounts_found_here_and_uses_each_with_one_click() {
    check_viewports(
        include_str!("fixtures/models-found.js"),
        "accounts found on this computer",
    );
}

#[test]
fn first_model_on_a_new_computer_takes_one_press_and_becomes_the_default() {
    check_viewports(include_str!("fixtures/first-model.js"), "first model");
}

#[test]
fn every_way_to_sign_in_is_one_list_and_a_key_never_stays_on_the_page() {
    check_viewports(include_str!("fixtures/sign-in-list.js"), "list of sign-ins");
}

#[test]
fn key_prefixes_match_sign_ins_table() {
    let parse_list = |source: &str, needle: &str| -> Vec<String> {
        let start = source.find(needle).expect(needle);
        let after = &source[start + needle.len()..];
        let eq = after.find('=').expect("equals sign");
        let rhs = &after[eq + 1..];
        let open = rhs.find('[').expect("opening bracket");
        let inside = &rhs[open + 1..];
        let close = inside.find(']').expect("closing bracket");
        let body = inside[..close].trim().trim_end_matches(',');
        serde_json::from_str(&format!("[{body}]")).expect("string list")
    };
    let rust = include_str!("../../eva-plugins/src/sign_ins.rs");
    let js = include_str!("../web/ui/sign-in-list.js");
    let rust_keys = parse_list(rust, "const KEYS:");
    let js_keys = parse_list(js, "const KEY_PREFIXES");
    assert!(!rust_keys.is_empty());
    assert_eq!(
        js_keys, rust_keys,
        "KEY_PREFIXES in sign-in-list.js drifted from KEYS in sign_ins.rs"
    );
}

#[test]
fn a_refused_key_is_said_and_changed_on_the_models_page() {
    check_viewports(include_str!("fixtures/account-key.js"), "account key");
}

#[test]
fn a_chat_of_another_program_opens_here() {
    check_viewports(include_str!("fixtures/bring-chat.js"), "bringing a chat along");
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
fn several_apps_connect_at_once_and_say_what_they_may_do() {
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
fn live_helpers_stay_with_their_chat_turn_and_work_session() {
    check_viewports(include_str!("fixtures/live-helpers.js"), "live helper progress");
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
fn agent_hub_finds_pending_agents_opens_their_chat_and_refreshes_in_place() {
    check_viewports(include_str!("fixtures/agent-hub.js"), "Agent attention, search and refresh");
}

#[test]
fn hosted_suggestions_explain_access_and_keep_drafts_until_notes_are_saved() {
    check_viewports(include_str!("fixtures/agent-suggestions.js"), "Hosted suggestion review");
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
fn companion_keeps_choices_tells_the_truth_and_covers_no_control() {
    check_viewports(include_str!("fixtures/companion.js"), "Companion moods and places");
}

#[test]
fn companion_loads_choices_saved_by_older_versions() {
    let Some(browser) = find_headless_browser() else {
        eprintln!("Skipping saved companion choices. No headless browser installed.");
        return;
    };
    let (mut session, deadline) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    let addr = handle.addr();
    wait_for_http_ready(addr, "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    session
        .open_and_wait(
            &format!("http://{addr}/#/settings"),
            1280,
            800,
            false,
            "!!document.querySelector('#settings-guide-open')",
            "Settings with the first companion",
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .unwrap();
    let save = r##"(async () => {
        localStorage.setItem("eva.studio.pet", JSON.stringify({
            kind: "fox", name: "Copper", color: "#aa5500", place: "float", x: .1, y: .9, still: true, accent: "violet"
        }));
        window.beforeReload = true;
        setTimeout(() => location.reload());
        return "ok";
    })()"##;
    session.eval_promise(save, deadline, "save an older choice").unwrap();
    session
        .wait_for_expression(
            "!window.beforeReload && !!document.querySelector('.pet .pet-sprite') && !!document.querySelector('#settings-guide-open')",
            "Settings after a reload",
            1280,
            800,
            false,
            std::time::Instant::now() + DEFAULT_STATE_WAIT_TIMEOUT,
            DEFAULT_STATE_WAIT_TIMEOUT,
        )
        .unwrap();
    let result = session.eval_promise(include_str!("fixtures/companion-saved.js"), deadline, "saved companion choices");
    handle.stop();
    assert_eq!(result.unwrap(), serde_json::json!("ok"));
}

#[test]
fn agent_screen_shows_live_pictures_approvals_and_page_errors_without_losing_the_keyboard() {
    check_viewports(include_str!("fixtures/agent-screen.js"), "Agent screen panel");
}

#[test]
fn app_briefing_starts_with_no_accounts_or_delivery() {
    check_viewports(include_str!("fixtures/briefing.js"), "App briefing");
}

#[test]
fn agent_studio_browses_local_pages_without_starting_external_actions() {
    check_viewports(include_str!("fixtures/agent-studio.js"), "Local agent workspace pages");
}

#[test]
fn a_setup_from_chat_waits_for_one_click_and_keeps_edits_between_pages() {
    check_viewports(include_str!("fixtures/chat-setup-card.js"), "setup card in Chat");
}

#[test]
fn the_mode_of_a_chat_is_one_word_in_the_message_box_and_goes_with_every_message() {
    check_viewports(include_str!("fixtures/chat-mode.js"), "modes in Chat");
}

#[test]
fn a_folder_from_chat_starts_after_one_click_and_its_card_follows_the_session() {
    check_viewports(include_str!("fixtures/chat-folder-card.js"), "folder card in Chat");
}

#[test]
fn a_new_session_can_make_its_folder_and_allow_everything_after_a_warning() {
    check_viewports(include_str!("fixtures/work-launch-everything.js"), "new folder and full access in the Work dialog");
}

#[test]
fn a_team_is_one_card_and_one_press_and_shows_who_starts_after_whom() {
    check_viewports(include_str!("fixtures/team-card.js"), "a team from Chat");
}

#[test]
fn a_routine_reads_in_the_persons_chrome_only_after_its_terms_and_ends_with_one_click() {
    check_viewports(include_str!("fixtures/routine-chrome.js"), "a routine in the person's Chrome");
}

#[test]
fn a_schedule_says_the_same_on_the_card_and_in_routines_with_its_next_dates() {
    check_viewports(include_str!("fixtures/routine-dates.js"), "days of a month, every few weeks and several times a day");
}

#[test]
fn an_answer_goes_to_the_phone_chat_only_after_a_tick_and_each_run_says_so() {
    check_viewports(include_str!("fixtures/routine-phone.js"), "the answer of a routine in the phone chat");
}

#[test]
fn an_unfinished_setup_shows_its_step_on_every_page() {
    check_viewports(include_str!("fixtures/setup-steps.js"), "steps of a setup");
}

#[test]
fn an_old_address_of_release_plans_opens_the_chats_and_says_why() {
    check_viewports(include_str!("fixtures/gone-page.js"), "a page that Eva no longer has");
    // The same from a bookmark, when Eva was not open yet.
    let Some(browser) = find_headless_browser() else { return };
    let (mut session, _) = CdpSession::launch_for_test(browser).expect("launch isolated browser");
    let handle = PreviewServer::bind("127.0.0.1:0").unwrap().spawn();
    wait_for_http_ready(handle.addr(), "/", DEFAULT_SERVER_READY_TIMEOUT).expect("preview ready");
    let opened = session.open_and_wait(
        &format!("http://{}/#/releases/rel_1", handle.addr()),
        390,
        844,
        false,
        "location.hash === '#/chat/eva/th-main' && !!document.querySelector('#chat-input') && !!document.querySelector('#studio-flash')?.textContent.includes('no longer has release plans')",
        "the chats with the sentence",
        DEFAULT_STATE_WAIT_TIMEOUT,
    );
    handle.stop();
    opened.unwrap();
}

#[test]
fn another_eva_is_shown_as_text_and_copied_only_after_a_review() {
    check_viewports(include_str!("fixtures/other-evas.js"), "Evas on other computers");
}

#[test]
fn the_name_of_a_computer_in_a_message_becomes_a_chip_and_a_link() {
    check_viewports(include_str!("fixtures/computer-names.js"), "names of computers");
}

#[test]
fn an_open_chat_shows_what_is_written_into_it_from_another_computer() {
    check_viewports(include_str!("fixtures/chat-elsewhere.js"), "an open chat with news from elsewhere");
}

#[test]
fn a_computer_is_added_step_by_step_and_its_card_offers_a_way_out() {
    check_viewports(include_str!("fixtures/computers.js"), "Computers");
}

#[test]
fn work_shows_what_is_left_and_asks_before_removing_a_copy() {
    check_viewports(include_str!("fixtures/work-tidy.js"), "handover and work copies");
}

#[test]
fn library_searches_every_agent_and_an_app_names_the_agents_that_miss_it() {
    check_viewports(include_str!("fixtures/agents-everyone.js"), "All agents in Library and Plugins");
}

#[test]
fn a_second_enter_before_the_work_queue_receipt_guides_only_the_same_message() {
    check_viewports(include_str!("fixtures/work-fast-guidance.js"), "second Enter while queuing in Work");
}

#[test]
fn a_work_message_is_sent_once_when_the_person_leaves_before_the_answer() {
    check_viewports(include_str!("fixtures/work-send-leave.js"), "leaving a Work session while a message is sent");
}

#[test]
fn work_sessions_hold_messages_after_stop_and_can_be_named_archived_and_deleted() {
    check_viewports(include_str!("fixtures/work-session-manage.js"), "managing a Work session");
}

#[test]
fn what_a_person_writes_about_the_model_shows_with_undo_and_research_shows_its_pages() {
    check_viewports(include_str!("fixtures/own-words.js"), "own words and sources");
}

#[test]
fn side_list_archive_projects_search_and_menus_work_from_a_non_chat_start_page() {
    check_viewports(
        include_str!("fixtures/side-list-other-pages.js"),
        "side list and menus on a non-Chat start page",
    );
}

#[test]
fn the_chosen_mode_carries_over_to_new_chats_and_work_and_allow_everything_boxes_start_off() {
    check_viewports(include_str!("fixtures/mode-carry-over.js"), "mode carry-over and boxes off");
}

#[test]
fn continuing_a_chat_as_a_work_session_keeps_the_chats_mode() {
    check_viewports(include_str!("fixtures/chat-to-work-mode.js"), "chat to Work mode handoff");
}

#[test]
fn a_folder_card_shows_the_chats_mode_and_follows_an_auto_started_session() {
    check_viewports(include_str!("fixtures/chat-folder-mode.js"), "folder card mode and auto-start");
}

#[test]
fn a_second_session_in_a_folder_without_git_never_picks_separate_worktree() {
    check_viewports(include_str!("fixtures/work-no-git-worktree.js"), "no worktree without Git");
}

#[test]
fn a_work_project_with_empty_saved_mode_shows_the_mode_start_now_will_use() {
    check_viewports(include_str!("fixtures/work-empty-mode-label.js"), "empty saved Work mode label");
}

#[test]
fn search_finds_allow_everything_by_both_allow_everything_and_full_access() {
    check_viewports(include_str!("fixtures/search-allow-everything.js"), "Search finds Allow everything and Full access");
}

#[test]
fn local_task_agent_reviews_a_bounded_chat_reference_before_sending() {
    check_viewports(include_str!("fixtures/chat-local-task.js"), "Local task agent");
}

#[test]
fn recurring_chat_request_reviews_agent_model_and_time_before_saving() {
    check_viewports(include_str!("fixtures/chat-schedule.js"), "Schedule in Chat");
}

#[test]
fn chat_notebook_keeps_a_recap_separate_until_the_owner_saves() {
    check_viewports(include_str!("fixtures/chat-notebook.js"), "Chat notebook");
}

#[test]
fn a_conversation_keeps_its_history_when_work_starts_and_access_changes() {
    check_viewports(include_str!("fixtures/project-conversation.js"), "same chat after opening a project");
}

#[test]
fn workbench_links_follow_the_launched_run_during_and_after_chat() {
    check_viewports(include_str!("fixtures/chat-runs.js"), "Workbench links and progress in Chat");
}

#[test]
fn a_blocked_read_offers_the_draft_pickers_without_resending() {
    check_viewports(include_str!("fixtures/chat-file-recovery.js"), "Chat file recovery");
}
