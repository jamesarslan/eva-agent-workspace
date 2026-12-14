# Feature Parity

Eva replaces four earlier programs: an older daemon, an older run tool, an older desktop program, and the phone app that talks to the daemon. This file lists the abilities carried over from them. Every `kept` row names one or more test functions in this workspace that prove the ability still works.

The test `parity_doc_matches_workspace_tests` (`crates/xtask/tests/parity.rs`) reads this file and fails when a listed test disappears or a row lacks a valid verdict (`kept`, `kept, unproven`, `bring back`, `moved` or `dropped`). If your change removes, renames or changes one of these abilities or tests, update its row in the same pull request.

## Older daemon

| Ability | Verdict | Proof or notes |
| --- | --- | --- |
| Review settings in English and Swedish before connecting a model | kept | `eva-web::settings_guide_reviews_in_english_and_swedish_without_a_model` |
| Preview a first project check, cleanup review, comparison or skill draft | kept | `eva-templates::project_first_check_and_cleanup_need_only_a_code_folder_and_tool_model`, `eva-templates::skill_and_evidence_drafts_keep_pasted_examples_in_chat` |
| Daily overview, read-only CLI and review links | kept | `eva-daemon::today_counts_pending_cards_without_returning_or_preparing_them`, `eva-daemon::today_details_limit_proofs_and_do_not_return_prompts_or_commands`, `eva-cli::today_reads_only_summary_routes_and_keeps_private_content_out_of_both_formats`, `eva-web::today_opens_the_right_review_without_launching_work_in_headless_browser` |
| Turn a report into a guarded draft with template preview | kept | `eva-templates::bug_report_needs_an_expected_result_and_a_saved_factory_in_a_code_folder`, `eva-web::recipe_links_open_and_preview_without_starting_a_job` |
| Every web route answers as before | kept | `eva-daemon::legacy_and_phone_routes_serve_expected_fields` |
| Work distinguishes payment, rate limits and connection problems without changing accounts | kept | `eva-daemon::provider_recovery_distinguishes_payment_rate_access_timeout_and_outage_without_echoes`, `eva-daemon::rate_hints_round_up_valid_delays_and_discard_ambiguous_values` |
| Choose an agent account and review the draft in Work | kept | `eva-web::model_connections_review_chat_draft_and_guard_work_launch_in_headless_browser`, `eva-web::model_connections_recover_without_redirecting_session_or_losing_draft`, `eva-daemon::pinned_omp_resumes_the_same_conversation_and_refuses_a_changed_model` |
| Check credentials and isolate sessions across stops and reconnects | kept | `eva-daemon::account_routes_keep_names_distinct_and_never_echo_keys`, `eva-daemon::authorization_routes_bind_each_attempt_to_one_owner_and_one_use`, `eva-daemon::stop_and_end_cancel_preflight_and_failed_first_send_preserves_profile`, `eva-daemon::cli_lane_cannot_change_account_or_destination_between_tool_calls`, `eva-daemon::freehand_checks_load_identity_and_removes_private_endpoints_from_events` |
| Sign-in with a token | kept | `eva-daemon::bearer_accepts_matching_token`, `eva-daemon::bearer_rejects_missing_wrong_or_malformed`, `eva-daemon::router_bearer_layer_guards_api_except_health`, `eva-daemon::token_set_accepts_right_token_rejects_wrong_token_and_health_omits_not_set_up` |
| Chat with model lanes that fall back in order | kept | `eva-daemon::old_models_config_and_new_lanes_config_make_identical_calls_in_order`, `eva-router::router_reports_hops_and_failover_to_progress`, `eva-turns::failover_when_first_lane_down_and_second_answers_clean_session`, `eva-daemon::harness_failover_before_output_emits_progress_and_answers_on_backup` |
| Command-line lanes | kept | `eva-router::cli_lane_pipes_history_and_without_cli_lanes_filters_it`, `eva-router::cli_lane_respects_unbounded_vs_timed_limits_and_reports_timeout_in_plain_words`, `eva-router::probe_all_checks_vertex_openai_and_cli_lanes` |
| Eva's actions (start a run, change memory, save to a space, queue a draft) in the classic chat engine | kept | `eva-daemon::patch_memory_writes_state_and_audit_and_enforces_capability`, `eva-daemon::save_space_writes_page_and_audit_and_enforces_capability`, `eva-daemon::queue_draft_runs_evidence_gate_and_blocks_secret_hit`, `eva-daemon::delegate_forge_blocks_readonly_lane_and_low_capability`, `eva-daemon::chat_delegation_launches_through_the_resolver` |
| Eva's actions (start a run, change memory, save to a space, queue a draft) in the new chat engine | kept | `eva-daemon::five_tools_valid_and_invalid_arguments_and_side_effects`, `eva-daemon::start_workbench_run_approval_approved_declined_and_unattended`, `eva-daemon::queue_draft_blocked_by_evidence_gate_records_notice_and_holds_draft` |
| Live look-ups by a helper agent in the classic engine | kept | `eva-daemon::detects_live_mcp_queries_and_parses_omp_ndjson`, `eva-daemon::chat_lane_routes_multi_source_to_parallel_and_single_source_unchanged`, `eva-daemon::parallel_turn_isolates_sources_marks_unchecked_ones_and_saves_reply` |
| Live look-ups by a helper agent in the new engine | kept | `eva-daemon::five_tools_valid_and_invalid_arguments_and_side_effects`, `eva-daemon::tool_list_workbench_block_and_lookup_presence_by_capability_and_omp` |
| Notes with speech | kept | `eva-daemon::whole_pipeline_on_a_fake_server_with_checkpoint_resume`, `eva-daemon::utterance_split_matches_reference_rules`, `eva-daemon::merge_rule_joins_same_language_neighbours_up_to_28s` |
| Recordings | kept | `eva-daemon::idempotent_insert_list_paging_and_overview`, `eva-daemon::state_machine_transitions`, `eva-daemon::requeue_rules_and_boot_recovery`, `eva-daemon::chat_message_wraps_recording_as_data_with_or_without_comment` |
| Memory | kept | `eva-daemon::core_state_yaml_caps_tokens_and_fts_archive_recalls`, `eva-daemon::patch_memory_writes_state_and_audit_and_enforces_capability` |
| Built-in routines | kept | `eva-daemon::overlap_is_skipped_and_recorded_and_a_slow_run_holds_the_routine`, `eva-daemon::timeout_reports_once_delivers_nothing_and_blocks_overlap_until_the_work_ends`, `eva-daemon::restart_mid_run_is_interrupted_once_and_never_rerun_for_its_slot`, `eva-daemon::missed_slot_is_recorded_once_and_noticed_once` |
| Routines made from plain words | kept | `eva-daemon::draft_parser_table`, `eva-daemon::custom_routines_http_auth_crud_validation_limits_and_builtin_separation`, `eva-daemon::custom_routine_run_answers_and_is_readable_in_chat_even_in_classic_mode` |
| Message-bot notices and approvals | kept | `eva-daemon::callback_data_round_trips_and_fits_telegrams_64_bytes`, `eva-daemon::workbench_cards_need_a_confirm_naming_the_command_other_cards_do_not`, `eva-daemon::progress_message_renders_live_line_and_recent_steps`, `eva-daemon::telegram_runs_message`, `eva-daemon::watcher_blocked_approvals_use_plain_guard_detail_and_hide_secrets` |
| Approvals of the new engine sent to the message bot | kept | `eva-daemon::harness_chat_approval_forwards_to_mock_telegram_and_resolves_cleanly`, `eva-daemon::harness_chat_approval_degrades_cleanly_when_telegram_disabled_or_missing` |
| Root link, bookmarks, sign-in and versioned web assets | kept | `eva-daemon::root_opens_current_interface_in_headless_browser`, `eva-daemon::app_routes_serve_eva_web_with_headers_and_refuse_traversal`, `eva-daemon::app_routes_enforce_cf_access_like_dashboard`, `eva-daemon::serve_app_asset_revalidates_the_entire_module_graph` |
| A chat waits for the correct approval, respects refusals and timeouts, and stops within one second while keeping a partial answer | kept | `eva-daemon::harness_approval_approve_deny_stop_changed_command_and_plain_tools_used`, `eva-daemon::harness_approval_repeat_cap_timeout_wording_and_disconnected_client`, `eva-daemon::harness_stop_cancels_within_one_second_and_stores_partial_answer`, `eva-daemon::session_allow_decide_skips_second_turn_same_thread_and_prompts_new_thread` |
| Chat approval API compatibility with the prior client (test fixture only) | kept | `eva-daemon::older_page_chat_shows_and_decides_turn_approval_in_headless_browser`, `eva-daemon::older_page_chat_stream_renders_and_decides_turn_approvals` |
| Evidence gate for drafts | kept | `eva-daemon::deterministic_secret_scanner_catches_tokens_and_hard_blocks`, `eva-daemon::tier4_safe_degrade_and_low_evidence_always_block_send`, `eva-daemon::queue_draft_runs_evidence_gate_and_blocks_secret_hit` |
| Database opens a file of the older version and the older version opens it again afterwards | kept | `eva-daemon::database_forward_and_backward_compatibility`, `eva-daemon::database_from_before_projects_opens_and_lists_old_chats_unchanged` |
| Settings file that does not parse is reported | kept | `eva-daemon::unparseable_settings_file_returns_plain_sentence_with_path_line_col_reason`, `eva-daemon::daemon_stops_with_plain_error_and_does_not_start_on_unparseable_settings_file` |
| Start a run from the web page, only in the folders the owner allows (switched-on project folders included) | kept | `eva-daemon::web_start_run_and_reply_routes_check_capability_folder_and_arguments`, `eva-daemon::launch_starts_only_in_allowed_folders_and_hands_wb_the_real_path`, `eva-daemon::a_link_that_leaves_an_allowed_folder_is_refused`, `eva-web::new_run_form_and_reply_box_in_headless_browser`, `eva-daemon::project_folders_are_run_folders_while_the_project_is_switched_on`, `eva-daemon::a_project_folder_is_allowed_with_what_is_inside_it`, `eva-daemon::a_link_that_leaves_a_project_folder_is_refused`, `eva-daemon::effective_workbench_counts_only_switched_on_projects` |
| A chat in a project starts its runs in the project's folder | kept | `eva-daemon::a_chat_in_a_project_starts_its_runs_in_the_project_folder`, `eva-daemon::a_chat_project_takes_the_place_of_the_default_folder` |
| Add a project inside Eva's home folder, including paths copied from Windows File Explorer | kept | `eva-web::add_project_uses_the_server_home_for_pasted_paths_in_headless_browser`, `eva-daemon::resolve_in_home_refuses_outside_links_dots_missing_files_and_hidden` |
| Change a run's folder and agent on its approval card before approving | kept | `eva-daemon::approving_with_a_changed_folder_starts_the_run_there`, `eva-daemon::approving_with_the_scratch_folder_makes_it_and_starts_there`, `eva-daemon::a_runs_folder_and_agent_change_only_through_checked_overrides`, `eva-daemon::a_retried_approval_with_other_changes_is_not_a_retry`, `eva-web::preview_checks_a_runs_changed_folder_and_agent_like_eva`, `eva-web::run_approval_card_folder_and_agent_in_headless_browser` |
| Streamed chat carries each piece under both field names | kept | `eva-daemon::filtered_delta_emit_and_flush_send_both_delta_and_text`, `eva-daemon::chat_stream_delta_events_include_both_names_for_both_engines` |

## Older run tool

| Ability | Verdict | Proof or notes |
| --- | --- | --- |
| Worktree per run | kept | `wb::untracked_only_clean_file_commits_with_real_sha_and_not_run_blocks_merge`, `wb::agent_committed_work_guardrails_empty_run_and_commit_failures`, `wb::closing_event_kinds_and_repo_git_exclude_across_outcomes` |
| Plan, build, check | kept | `wb::three_stage_run_cost_equals_sum_in_list_status_and_distil_event`, `wb::explain_loop_checkpoint_and_resume_replay`, `wb::verification_gate_distinguishes_not_run_pass_fail_and_blocked` |
| Repair passes | kept | `wb::retry_pass_all_fail_blocked_and_live_pass_progress`, `wb::retry_is_progress_and_all_passes_fail_emits_single_terminal_failure_with_check_reason` |
| Guard against secrets and risky files | kept | `wb::whole_patch_guardrails_catches_secrets_in_untracked_only_and_mixed_files`, `wb::detects_trojan_bidi_and_secrets`, `wb::guardrails_blocks_when_findings_present` |
| Never working on the main branch | kept | `wb::guardrails_blocks_when_run_committed_to_main_or_modified_main_files`, `wb::guardrails_blocks_when_run_commits_directly_to_main_with_nothing_on_its_branch`, `wb::guardrails_blocks_when_run_commits_to_both_via_cherry_pick` |
| Three modes (ask before building, build without asking, unattended) | kept | `wb::explain_loop_checkpoint_and_resume_replay`, `wb::none_of_the_flags_matches_baseline_events_and_batch_supports_env_vars`, `eva-factory::graph_invariants_across_levels`, `eva-cli::levels_dry_run_autonomous_gates_and_no_plain_merge`, `wb::safe_waits_on_the_plan_then_stops_at_a_risky_command`, `eva-cli::factory_levels_follow_the_work_level` |
| Approvals, inbox, and watch | kept | `wb::approval_prerequisite_blocks_unapproved_or_incomplete_checkpoints`, `wb::a_run_an_older_wb_blocked_while_planning_goes_back_to_the_pause_and_never_starts_on_a_reply`, `wb::a_reply_does_not_approve_a_finding_that_waits_for_approval_after_the_build`, `wb::critic_pass_revise_then_pass_and_never_satisfied`, `wb::suppresses_heartbeats_dedupes_restarts_and_suppresses_stale_approvals`, `wb::failed_and_blocked_suppress_stale_approvals_and_emit_digest` |
| Reply to a run that waits, also from the web page, with the reply text never read as an option | kept | `wb::reply_takes_everything_after_a_double_dash_as_feedback`, `eva-daemon::a_reply_reaches_wb_only_for_a_run_that_waits`, `eva-daemon::reply_command_puts_the_text_after_a_double_dash`, `eva-web::new_run_form_and_reply_box_in_headless_browser` |
| Batches with "after" links | kept | `wb::batch_after_links_enforce_dependency_order_and_reject_cycles`, `wb::batch_paused_plan_never_unlocks_a_dependent` |
| Swarm with a verifier | kept | `wb::rejects_overlapping_ownership_pre_launch`, `wb::composes_disjoint_patches_and_deterministic_checks_outrank_model_vote` |
| Prove | kept | `wb::prove_runs_multiple_harnesses_and_reports_comparison`, `wb::prove_denied_memory_never_invokes_harness_or_publishes_results`, `wb::strict_proof_keeps_failed_comparison_and_returns_failure`, `wb::proof_checks_committed_staged_untracked_and_replaced_tests`, `wb::proof_checks_require_each_expected_test_and_a_successful_footer`, `wb::cgroup_limits_respect_parent_pressure_and_missing_usage` |
| A check that was repaired is not reported as a failure | kept | `wb::retry_pass_all_fail_blocked_and_live_pass_progress`, `wb::repaired_high_reviewer_finding_emits_no_failure_notice_and_unrepaired_emits_one` |
| An agent's own commits are kept | kept | `wb::agent_committed_work_completes_merges_and_scans_intermediate_commits`, `wb::agent_committed_work_guardrails_empty_run_and_commit_failures` |
| Plan critic | kept | `wb::critic_pass_revise_then_pass_and_never_satisfied`, `wb::critic_and_reviewer_json_parsers_validate_schema_and_reject_garbage` |
| Three reviewers | kept | `wb::reviewers_approve_repair_block_and_use_base_commit_rules`, `wb::unreadable_answer_twice_is_no_verdict_and_blocks_only_with_strict_review` |
| Test of the tests | kept | `wb::negative_test_fails_on_base_passes_on_base_skipped_and_cleans_up_worktree`, `wb::test_file_path_matcher_covers_defaults_and_custom_patterns` |
| Policy file with forbidden commands and a size limit for a change | kept | `wb::policy_file_enforces_size_limits_forbidden_commands_and_protected_paths` |
| Test command found by itself for several languages | kept | `wb::auto_detect_runs_executable_gates_run_sh_and_returns_not_run_for_empty_repo` |
| Builders that only answer with text can write files | kept | `wb::text_only_builder_applies_clean_blocks_rejects_unsafe_and_skips_when_tools_edited` |
| A lesson kept from each run | kept | `wb::lessons_ledger_records_redacts_injects_and_clears` |
| A model per role | kept | `wb::per_role_profiles_route_spec_build_and_review_to_assigned_harnesses` |
| What a run would load, shown before it starts | kept | `wb::run_preview_shows_rules_policy_checks_and_lessons_without_executing` |
| Friction ledger and tuning from it | kept | `wb::lessons_ledger_records_redacts_injects_and_clears` |
| Set of curated skills shipped with the tool | kept | `wb::curated_skills_list_show_and_inject_into_run_and_preview` |
| Local model found by itself and not on one fixed port | kept | `wb::local_auto_discovers_running_server_on_non_default_port` |
| Task templates | moved | Moved to factory jobs in `eva-factory` and `eva factory`. |
| Tool sets per run | moved | Moved to plugins and starter kits named by a factory job. |
| Protected paths, a named merge target, forbidden commands, and a size limit for a change | kept | `wb::policy_file_enforces_size_limits_forbidden_commands_and_protected_paths`, `wb::protect_pauses_approves_rejects_and_blocks_in_dark_mode`, `wb::merge_into_side_branch_leaves_dirty_checkout_untouched_and_refuses_main_without_allow_main`, `wb::balanced_pauses_on_a_risky_command_turbo_does_not`, `wb::safe_stops_at_a_built_in_protected_path_and_refuses_workers_it_cannot_hold`, `wb::balanced_planning_risky_command_pauses_with_findings_instead_of_blocking`, `wb::forbidden_planning_command_stops_the_run_and_stays_stopped` |

## Older desktop program

| Ability | Verdict | Proof or notes |
| --- | --- | --- |
| Look at this computer's hardware | kept | `eva-hardware::test_detect_linux_merges_sysfs_and_nvidia_smi`, `eva-hardware::test_detect_windows_reads_registry`, `eva-hardware::test_detect_apple_reads_metal_or_estimates`, `eva-cli::hardware_json_has_expected_keys` |
| Recommend a model that fits | kept | `eva-recommend::golden_cases_match_python_exactly`, `eva-recommend::test_apple_matrix`, `eva-recommend::test_other_backends_get_a_fitting_pick`, `eva-cli::recommend_reports_given_and_assumed_facts` |
| Install an engine | kept | `eva-engines::test_install_unpacks_and_marks`, `eva-engines::test_install_unpacks_a_windows_zip`, `eva-engines::test_install_refuses_to_replace_a_running_engine`, `eva-cli::install_declines_on_no_and_succeeds_with_yes_and_backend_override` |
| List and download models with checked sums | kept | `eva-catalog::test_shipped_catalog_is_valid`, `eva-catalog::fetch_downloads_and_verifies_over_loopback`, `eva-catalog::fetch_checksum_mismatch_removes_part`, `eva-cli::models_get_fetches_verifies_sends_env_token_and_never_prints_it`, `eva-cli::models_get_refuses_wrong_checksum` |
| Start and stop a model server | kept | `eva-engines::start_status_logs_and_stop_lifecycle`, `eva-engines::stop_never_kills_reused_pid_and_removes_stale_record`, `eva-cli::serve_start_status_logs_and_stop_plain_and_json` |
| A key on the model server | kept | `eva-engines::start_generates_key_stores_in_vault_writes_owner_only_file_and_cleans_on_stop`, `eva-cli::serve_requires_key_protects_endpoints_and_cleans_up_key_file`, `eva-cli::refusal_without_key_shows_plain_sentence_in_endpoints_lanes_and_doctor` |
| Find and attach a running model server | kept | `eva-endpoints::recorded_ollama_is_classified`, `eva-endpoints::recorded_lmstudio_is_classified`, `eva-endpoints::llamacpp_identified_by_header_with_loaded_context`, `eva-endpoints::scan_describes_and_skips_the_managed_port`, `eva-setup::endpoint_scan_offers_first_healthy_local_server`, `eva-cli::endpoints_probes_canned_loopback_server` |
| Hosted services by address and key | kept | `eva-cli::add_checks_four_outcomes_and_never_leaks_planted_key`, `eva-cli::add_list_and_remove_with_vault_checks_key_and_never_leaks_secret`, `eva-daemon::env_and_vault_lanes_send_bearer_keys_skip_not_ready_and_never_leak_secret`, `eva-router::openai_lane_sends_configured_bearer_key_and_not_ready_lane_is_skipped` |
| Hosted service that speaks the Messages form | kept | `eva-router::messages_api_lane_sends_headers_system_and_parses_content_blocks` |
| Import earlier chats of coding agents | kept | `eva-sessions::test_full_turns_omp_and_pi`, `eva-sessions::test_full_turns_claude`, `eva-sessions::test_full_turns_codex_plain_and_zst`, `eva-sessions::test_full_turns_opencode`, `eva-sessions::carry_over_tool_session_and_idempotence`, `eva-cli::history_carry_imports_local_tool_session_and_marks_origin` |
| Other computers over SSH with the post-quantum rule | kept | `eva-machines::test_parse_kex_algorithm_and_is_pq_kex`, `eva-machines::test_check_reports_pq_kex_on_posix_and_windows`, `eva-machines::test_require_pq_kex_defaults_off_and_passes_kex_option_to_every_ssh_call`, `eva-cli::forward_refuses_classic_kex_when_require_pq_is_on` |
| Forwards to a model server on another computer | kept | `eva-machines::test_forward_reuses_live_record_and_prefers_saved_port`, `eva-machines::test_forward_argv_binds_loopback_only_and_carries_no_secrets`, `eva-machines::test_list_forwards_open_count_and_unforward_live_stale_and_reused_pid`, `eva-cli::forward_picks_free_port_and_prints_next_step` |
| Starter kits | kept | `eva-kits::test_shipped_kits_load`, `eva-kits::test_detect_table`, `eva-kits::test_plan_through_project_setup`, `eva-cli::kits_list_suggest_show_and_plan_against_temp_folder` |
| Packs | kept | `eva-packs::plan_all_builtin_packs_across_hardware_profiles`, `eva-packs::apply_stop_halfway_and_resume_without_repeating_finished_steps`, `eva-packs::two_packs_sharing_a_model_keep_it_until_both_removed_and_never_touch_user_files`, `eva-cli::packs_list_show_plan_setup_and_remove_offline`, `eva-daemon::packs_routes_token_shapes_lifecycle_stop_resume_409_and_shared_remove` |
| Health checks | kept | `eva-doctor::test_rows_follow_the_contract`, `eva-doctor::test_counts_and_render`, `eva-doctor::test_settings_file_states`, `eva-doctor::test_sign_in_token_states`, `eva-cli::doctor_json_has_expected_keys` |
| Start with the computer | kept | `eva-setup::linux_full_setup_and_idempotence`, `eva-setup::macos_setup_idempotence_and_uninstall`, `eva-setup::windows_rules_data_dir_inheritance_and_schtasks_autostart`, `eva-setup::pins_systemd_unit_text`, `eva-setup::pins_launchd_plist_text`, `eva-setup::pins_windows_schtasks_command_lines` |
| Uninstall that leaves another install alone | kept | `eva-setup::linux_foreign_unit_is_never_overwritten_stopped_or_removed`, `eva-setup::macos_and_windows_foreign_units_are_protected`, `xtask::install_sh_uninstall_leaves_other_eva_unit_and_default_data_alone`, `xtask::install_sh_uninstall_macos_launchd_ownership` |
| Light and dark | kept | `eva-web::preview_desktop_and_phone_light_and_dark_in_headless_browser`, `eva-web::brand_mark_renders_with_nonzero_size_in_light_dark_and_phone_in_headless_browser` |
| Open a coding agent in a folder with a chosen model | kept | `wb::launch_coding_agent_passes_chosen_model_and_plugin_handoff_safely` |
| List of running sessions with End | kept | `eva-web::sessions_view_level_gating_detail_end_and_resume_in_headless_browser`, `eva-web::preview_serves_sessions_detail_end_resume_and_custom_mcp_servers` |
| What each coding agent reads in a folder | kept | `eva-lookaround::inspect_agent_files_identifies_each_agents_instruction_files`, `eva-cli::look_agents_prints_and_emits_json` |
| Folder trust | kept | `wb::folder_trust_blocks_untrusted_launch_and_persists_trust_and_revoke` |
| Plugins handed to coding agents | kept | `wb::launch_coding_agent_passes_chosen_model_and_plugin_handoff_safely` |
| Setup steps that act from the web page | kept | `eva-web::first_steps_actions_run_live_checks_directly_from_web_page`, `eva-web::first_steps_three_states_skip_settings_and_responsive_in_headless_browser` |
| Windows first run, service recovery and separate desktop shortcuts | kept | `eva-cli::failed_task_registration_keeps_and_reports_the_previous_level`, `eva-cli::windows_shortcut_writes_lnk_and_silent_launcher_and_removes_both`, `eva-cli::windows_shortcut_preserves_another_launchers_link` |
| MCP servers added by command or address | kept | `eva-daemon::custom_mcp_routes_enforce_auth_crud_and_sandbox_approval`, `eva-web::plugins_custom_mcp_servers_crud_and_sandbox_confirm_in_headless_browser` |
| More kinds of hosted service and a context size per connection | kept | `eva-router::lane_config_supports_provider_kinds_and_custom_context_window` |
| Pairing through SSH and taking the key back on remove | kept | `eva-machines::remove_machine_revokes_tagged_ssh_key_and_reports_offline_warning` |
| A daemon with no sign-in token serves nothing but a health line | kept | `eva-daemon::no_token_refuses_every_route_group_and_keeps_health_and_sign_in_shell_open`, `eva-daemon::bearer_unset_or_blank_refuses_everything` |
| Three always-visible spaces (Chat, Work, Build) with lean composer, server-side stop, and keyboard question answers | kept | `eva-web::three_levels_chat_work_build_in_headless_browser`, `eva-web::chat_composer_strip_and_quick_run_in_headless_browser`, `eva-web::keyboard_question_nav_and_chat_stop_in_headless_browser`, `eva-web::csp_and_anti_slop_craft_rules` |
| Live persistent coding sessions in Work (project previews, task progress, requests, SSE replay, queue/steer/interrupt, approvals, and per-project sandbox) | kept | `eva-daemon::work_task_summary_is_bounded_and_contains_no_event_details`, `eva-daemon::work_activity_preserves_live_rows_and_marks_partial_history`, `eva-daemon::resume_endpoint_relaunches_stopped_sessions_and_refuses_the_rest`, `eva-web::preview_work_api_follows_the_work_contract`, `eva-web::work_hub_projects_launcher_and_options_in_headless_browser`, `eva-web::work_needs_you_session_approval_and_form_in_headless_browser`, `eva-web::work_session_timeline_resume_and_history_in_headless_browser`, `eva-web::work_zero_horizontal_overflow_across_viewports_and_themes`, `eva-web::watch_factory_demo_steers_only_example_sessions_in_headless_browser`, `eva-daemon::omp_display_cards_only_surface_explicit_advice_and_peer_messages`, `eva-daemon::attached_agent_under_a_shell_only_allows_preview`, `eva-daemon::only_explicitly_enabled_canonical_projects_in_the_terminal_policy` |
| Build factories server folder picker, proof-checked configuration, proof ledger, and FreeHand connection switcher with remote callback relay | kept | `eva-web::preview_serves_proofs_and_freehand_connection_and_callback_routes`, `eva-web::build_factory_folder_picker_proofs_sandbox_and_freehand_in_headless_browser`, `eva-web::remote_chatgpt_callback_helper_and_404_fallbacks_in_headless_browser` |
| Native model choices in Work, including pinned providers | kept | `eva-daemon::eva_work_presets_use_ready_models_in_the_owners_order_without_connection_details`, `eva-daemon::eva_work_pins_one_provider_and_preserves_it_after_an_unsuccessful_launch`, `eva-daemon::omp_assistant_failure_is_visible_even_without_streamed_updates` |
| Plugin account choices and tool discovery | kept | `eva-web::plugin_account_engines_and_tools_refresh_in_headless_browser`, `eva-daemon::eva_plugin_picker_narrows_agent_access_and_preserves_explicit_routines`, `eva-mcp::windows_npx_uses_the_matching_node_and_keeps_each_argument_literal`, `eva-plugins::blender_windows_folders_and_quoted_executables_work_for_eva_and_omp` |
| Native Chat checks advertised GitHub tools and ranks only the returned page | kept | `eva-daemon::github_native_uses_advertised_tools_and_ranks_before_truncation`, `eva-daemon::github_ranks_explicit_dates_and_marks_ambiguous_or_incomplete_pages`, `eva-daemon::github_releases_use_publication_time_and_commit_queries_keep_their_order`, `eva-daemon::github_catalogue_targets_exact_schemas_and_excludes_custom_accounts` |
| Keyless search and local browser tests | kept | `eva-plugins::free_search_is_first_in_search_and_needs_no_credentials_or_local_launcher`, `eva-cli::browser_checks_are_limited_to_paths_on_the_selected_local_app`, `eva-cli::browser_checks_render_a_local_test_page_with_a_fresh_profile` |

## Phone program

| Ability | Verdict | Proof or notes |
| --- | --- | --- |
| Offer a verified local phone address when a VPN captures the default route on Linux | kept | `eva-pair::linux_lan_preserves_normal_sources_and_only_probes_on_vpn`, `eva-pair::linux_vpn_lan_requires_a_single_verified_default`, `eva-pair::linux_vpn_lan_excludes_virtual_down_and_stale_sources`, `eva-pair::linux_vpn_lan_checks_device_carrier_and_bridge_membership` |
| Routes called by the phone serve the fields it reads (`/api/health`, `/api/overview`, `/api/approvals`, `/api/dots/{id}/chat/stream` per `docs/stream-contract.md`, `/api/dots/{id}/messages`, `/api/dots/{id}/activity`, `/api/dots/{id}/threads`, `/api/runs`, `/api/workbench/route`, `/api/routines`, `/api/connectors`, `/api/recordings`) | kept | `eva-daemon::legacy_and_phone_routes_serve_expected_fields`, `eva-daemon::chat_stream_delta_events_include_both_names_for_both_engines`, `eva-daemon::projects_need_token_and_chats_carry_project_ids` |
| Feature flags it asks for | kept | `eva-daemon::legacy_and_phone_routes_serve_expected_fields` |
| Streamed chat with the field name it reads | kept | `eva-daemon::filtered_delta_emit_and_flush_send_both_delta_and_text`, `eva-daemon::chat_stream_delta_events_include_both_names_for_both_engines`, `eva-daemon::recorded_chat_stream_matches_stream_contract_doc` |
| Routines list it reads includes routines made from plain words | kept | `eva-daemon::legacy_and_phone_routes_serve_expected_fields` |
| Feature flags for the newer functions | kept | `eva-daemon::legacy_and_phone_routes_serve_expected_fields` |
| Phone can reach a fresh install over the home network with a token | kept | `eva-cli::serve_lan_refuses_without_token_and_applies_with_generated_token_preserving_config` |

### Checking a batch in automation

Use `wb batch tasks.json --require-check --require-success --json` for a job that must
finish with checks. A task waiting for approval cannot unlock a dependent. After resolving
it, queue only the remaining work and remove `after` references to fulfilled tasks outside
the new batch. The scheduler does not automatically retry skipped tasks.

The `completed` array retains every returned run summary, including paused and blocked runs.
Check `all_succeeded` for the overall result. With `--require-success`, an empty batch or
a run that did not finish successfully exits nonzero. `--require-check` separately requires
verification to run. A proof blocked by the memory guard exits nonzero without writing a
comparison. Use a fresh output directory for each proof to avoid reading an older report.

Use `wb prove --require-solved` when every benchmark case must pass. It still saves the
comparison for review and exits nonzero if any case was unsolved. Without that flag a
completed comparison exits successfully even if a case failed. Both modes record
`all_solved` in the report and omit patch text when the diff scanner reports a finding.


Each proof suite uses a fresh directory, a copy of the same candidate source and the
original tests. Both suites must report all expected methods and a successful test count.
The harness timeout applies separately to each suite, with a 30 second maximum per suite.
These checks run code with the worker's permissions. Use an isolated worker for untrusted code.
