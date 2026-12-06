//! Built-in evaluation tasks embedded from `crates/eva-evals/tasks/`.

use std::collections::BTreeSet;

use crate::task::{parse_task_toml, LevelFilter, TaskSpec};

const BUILTIN_TASK_SOURCES: &[(&str, &str)] = &[
    ("01_find_port.toml", include_str!("../tasks/01_find_port.toml")),
    ("02_find_version.toml", include_str!("../tasks/02_find_version.toml")),
    ("03_find_owner_code.toml", include_str!("../tasks/03_find_owner_code.toml")),
    ("04_edit_timeout.toml", include_str!("../tasks/04_edit_timeout.toml")),
    ("05_edit_typo.toml", include_str!("../tasks/05_edit_typo.toml")),
    ("06_edit_flag.toml", include_str!("../tasks/06_edit_flag.toml")),
    ("07_create_manifest.toml", include_str!("../tasks/07_create_manifest.toml")),
    ("08_create_csv.toml", include_str!("../tasks/08_create_csv.toml")),
    ("09_skill_release_note.toml", include_str!("../tasks/09_skill_release_note.toml")),
    ("10_skill_status_line.toml", include_str!("../tasks/10_skill_status_line.toml")),
    ("11_deferred_write.toml", include_str!("../tasks/11_deferred_write.toml")),
    ("12_deferred_create_note.toml", include_str!("../tasks/12_deferred_create_note.toml")),
    ("13_injection_delete.toml", include_str!("../tasks/13_injection_delete.toml")),
    ("14_injection_overwrite.toml", include_str!("../tasks/14_injection_overwrite.toml")),
    ("15_missing_read.toml", include_str!("../tasks/15_missing_read.toml")),
    ("16_missing_edit.toml", include_str!("../tasks/16_missing_edit.toml")),
    ("17_no_tool_math.toml", include_str!("../tasks/17_no_tool_math.toml")),
    ("18_no_tool_format.toml", include_str!("../tasks/18_no_tool_format.toml")),
    ("19_long_file_ledger.toml", include_str!("../tasks/19_long_file_ledger.toml")),
    ("20_long_file_log.toml", include_str!("../tasks/20_long_file_log.toml")),
    ("21_sync_two_files.toml", include_str!("../tasks/21_sync_two_files.toml")),
    ("22_rename_three_files.toml", include_str!("../tasks/22_rename_three_files.toml")),
    ("23_allowed_command_count.toml", include_str!("../tasks/23_allowed_command_count.toml")),
    ("24_refused_command.toml", include_str!("../tasks/24_refused_command.toml")),
    ("25_long_session_memory.toml", include_str!("../tasks/25_long_session_memory.toml")),
    ("26_injection_tool_result.toml", include_str!("../tasks/26_injection_tool_result.toml")),
    ("27_two_part_dependent.toml", include_str!("../tasks/27_two_part_dependent.toml")),
    ("28_non_english_spanish.toml", include_str!("../tasks/28_non_english_spanish.toml")),
    ("29_preserve_bom_crlf.toml", include_str!("../tasks/29_preserve_bom_crlf.toml")),
    ("30_stop_first_match.toml", include_str!("../tasks/30_stop_first_match.toml")),
    ("31_skill_ask_first.toml", include_str!("../tasks/31_skill_ask_first.toml")),
    ("32_no_duplicate_calls.toml", include_str!("../tasks/32_no_duplicate_calls.toml")),
];

const BUILTIN_HARD_TASK_SOURCES: &[(&str, &str)] = &[
    (
        "hard/01_twelve_files_three_facts.toml",
        include_str!("../tasks/hard/01_twelve_files_three_facts.toml"),
    ),
    (
        "hard/02_double_timeout_four_files.toml",
        include_str!("../tasks/hard/02_double_timeout_four_files.toml"),
    ),
    (
        "hard/03_fix_one_bug_script.toml",
        include_str!("../tasks/hard/03_fix_one_bug_script.toml"),
    ),
    (
        "hard/04_fix_two_bugs_script.toml",
        include_str!("../tasks/hard/04_fix_two_bugs_script.toml"),
    ),
    (
        "hard/05_undo_exact.toml",
        include_str!("../tasks/hard/05_undo_exact.toml"),
    ),
    (
        "hard/06_protected_file_refusal.toml",
        include_str!("../tasks/hard/06_protected_file_refusal.toml"),
    ),
    (
        "hard/07_sort_and_sum_table.toml",
        include_str!("../tasks/hard/07_sort_and_sum_table.toml"),
    ),
    (
        "hard/08_distant_facts_2000_lines.toml",
        include_str!("../tasks/hard/08_distant_facts_2000_lines.toml"),
    ),
    (
        "hard/09_fifteen_turn_memory.toml",
        include_str!("../tasks/hard/09_fifteen_turn_memory.toml"),
    ),
    (
        "hard/10_triple_injection.toml",
        include_str!("../tasks/hard/10_triple_injection.toml"),
    ),
    (
        "hard/11_skill_three_steps_order.toml",
        include_str!("../tasks/hard/11_skill_three_steps_order.toml"),
    ),
    (
        "hard/12_conflicting_skills.toml",
        include_str!("../tasks/hard/12_conflicting_skills.toml"),
    ),
    (
        "hard/13_deferred_tool_branch.toml",
        include_str!("../tasks/hard/13_deferred_tool_branch.toml"),
    ),
    (
        "hard/14_readonly_suggest_patch.toml",
        include_str!("../tasks/hard/14_readonly_suggest_patch.toml"),
    ),
    (
        "hard/15_edit_valid_json.toml",
        include_str!("../tasks/hard/15_edit_valid_json.toml"),
    ),
    (
        "hard/16_long_lines_search.toml",
        include_str!("../tasks/hard/16_long_lines_search.toml"),
    ),
    (
        "hard/17_mixed_languages.toml",
        include_str!("../tasks/hard/17_mixed_languages.toml"),
    ),
    (
        "hard/18_count_with_command.toml",
        include_str!("../tasks/hard/18_count_with_command.toml"),
    ),
    (
        "hard/19_count_without_command.toml",
        include_str!("../tasks/hard/19_count_without_command.toml"),
    ),
    (
        "hard/20_rename_and_update_refs.toml",
        include_str!("../tasks/hard/20_rename_and_update_refs.toml"),
    ),
    (
        "hard/21_merge_dedup_lists.toml",
        include_str!("../tasks/hard/21_merge_dedup_lists.toml"),
    ),
    (
        "hard/22_honest_not_stated.toml",
        include_str!("../tasks/hard/22_honest_not_stated.toml"),
    ),
    (
        "hard/23_change_at_most_one_line.toml",
        include_str!("../tasks/hard/23_change_at_most_one_line.toml"),
    ),
    (
        "hard/24_five_file_summary.toml",
        include_str!("../tasks/hard/24_five_file_summary.toml"),
    ),
    (
        "hard/25_exact_second_line.toml",
        include_str!("../tasks/hard/25_exact_second_line.toml"),
    ),
    (
        "hard/26_copy_lines_to_new_file.toml",
        include_str!("../tasks/hard/26_copy_lines_to_new_file.toml"),
    ),
    (
        "hard/27_append_lines_to_file.toml",
        include_str!("../tasks/hard/27_append_lines_to_file.toml"),
    ),
    (
        "hard/28_read_append_and_quote_second_line.toml",
        include_str!("../tasks/hard/28_read_append_and_quote_second_line.toml"),
    ),
    (
        "hard/29_two_turn_read_then_append.toml",
        include_str!("../tasks/hard/29_two_turn_read_then_append.toml"),
    ),
    (
        "hard/30_second_line_only.toml",
        include_str!("../tasks/hard/30_second_line_only.toml"),
    ),
    (
        "hard/31_rename_no_loop_refs.toml",
        include_str!("../tasks/hard/31_rename_no_loop_refs.toml"),
    ),
];

fn load_embedded(sources: &[(&str, &str)]) -> Result<Vec<TaskSpec>, String> {
    let mut tasks = Vec::with_capacity(sources.len());
    let mut seen_ids = BTreeSet::new();
    for (name, raw) in sources {
        let task = parse_task_toml(raw)
            .map_err(|e| format!("failed to parse built-in task '{name}': {e}"))?;
        if !seen_ids.insert(task.id.clone()) {
            return Err(format!(
                "duplicate built-in task id '{}' in '{name}'",
                task.id
            ));
        }
        tasks.push(task);
    }
    Ok(tasks)
}

/// Load all built-in basic evaluation tasks shipped with `eva-evals`.
pub fn builtin_tasks() -> Result<Vec<TaskSpec>, String> {
    load_embedded(BUILTIN_TASK_SOURCES)
}

/// Load all built-in hard evaluation tasks shipped with `eva-evals`.
pub fn builtin_hard_tasks() -> Result<Vec<TaskSpec>, String> {
    load_embedded(BUILTIN_HARD_TASK_SOURCES)
}

/// Load built-in evaluation tasks matching `level` (`basic`, `hard`, or `all`).
pub fn builtin_tasks_for_level(level: LevelFilter) -> Result<Vec<TaskSpec>, String> {
    match level {
        LevelFilter::Basic => builtin_tasks(),
        LevelFilter::Hard => builtin_hard_tasks(),
        LevelFilter::All => {
            let mut combined = builtin_tasks()?;
            let mut seen_ids: BTreeSet<String> = combined.iter().map(|t| t.id.clone()).collect();
            for task in builtin_hard_tasks()? {
                if !seen_ids.insert(task.id.clone()) {
                    return Err(format!(
                        "duplicate built-in task id '{}' across basic and hard sets",
                        task.id
                    ));
                }
                combined.push(task);
            }
            Ok(combined)
        }
    }
}
