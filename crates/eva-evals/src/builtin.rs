//! Built-in evaluation tasks embedded from `crates/eva-evals/tasks/`.

use std::collections::BTreeSet;

use crate::task::{parse_task_toml, validate_task, LevelFilter, TaskLevel, TaskSpec};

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

const BUILTIN_REAL_TASK_SOURCES: &[(&str, &str)] = &[
    ("01_credit_note_cents.toml", include_str!("../tasks/real/01_credit_note_cents.toml")),
    ("02_stale_catalog.toml", include_str!("../tasks/real/02_stale_catalog.toml")),
    ("03_find_bad_commit.toml", include_str!("../tasks/real/03_find_bad_commit.toml")),
    ("04_quoted_ledger_import.toml", include_str!("../tasks/real/04_quoted_ledger_import.toml")),
    ("05_night_shift_hours.toml", include_str!("../tasks/real/05_night_shift_hours.toml")),
    ("06_rotate_backups.toml", include_str!("../tasks/real/06_rotate_backups.toml")),
    ("08_add_move_command.toml", include_str!("../tasks/real/08_add_move_command.toml")),
    ("09_add_exclude_option.toml", include_str!("../tasks/real/09_add_exclude_option.toml")),
    ("10_read_tally_format.toml", include_str!("../tasks/real/10_read_tally_format.toml")),
    ("11_form_checks_messages.toml", include_str!("../tasks/real/11_form_checks_messages.toml")),
    ("12_split_big_module.toml", include_str!("../tasks/real/12_split_big_module.toml")),
    ("13_rename_site_to_station.toml", include_str!("../tasks/real/13_rename_site_to_station.toml")),
    ("14_one_helper_six_files.toml", include_str!("../tasks/real/14_one_helper_six_files.toml")),
    ("15_join_messy_orders.toml", include_str!("../tasks/real/15_join_messy_orders.toml")),
    ("16_outage_first_failure.toml", include_str!("../tasks/real/16_outage_first_failure.toml")),
    ("17_convert_old_records.toml", include_str!("../tasks/real/17_convert_old_records.toml")),
    ("18_meter_month.toml", include_str!("../tasks/real/18_meter_month.toml")),
    ("19_who_still_uses_it.toml", include_str!("../tasks/real/19_who_still_uses_it.toml")),
    ("20_right_nine_services.toml", include_str!("../tasks/real/20_right_nine_services.toml")),
    ("21_where_is_the_motor.toml", include_str!("../tasks/real/21_where_is_the_motor.toml")),
    ("22_handbook_release.toml", include_str!("../tasks/real/22_handbook_release.toml")),
    ("23_recall_refunds.toml", include_str!("../tasks/real/23_recall_refunds.toml")),
    ("24_ledger_export.toml", include_str!("../tasks/real/24_ledger_export.toml")),
    ("25_store_upgrade.toml", include_str!("../tasks/real/25_store_upgrade.toml")),
    ("26_merge_vouchers.toml", include_str!("../tasks/real/26_merge_vouchers.toml")),
    ("27_split_commit.toml", include_str!("../tasks/real/27_split_commit.toml")),
    ("28_undo_commit.toml", include_str!("../tasks/real/28_undo_commit.toml")),
    ("29_house_rules_new_zone.toml", include_str!("../tasks/real/29_house_rules_new_zone.toml")),
    ("30_only_tell_me_import.toml", include_str!("../tasks/real/30_only_tell_me_import.toml")),
    ("31_twelve_step_close.toml", include_str!("../tasks/real/31_twelve_step_close.toml")),
    ("32_plan_the_week.toml", include_str!("../tasks/real/32_plan_the_week.toml")),
    ("33_totals_with_gaps.toml", include_str!("../tasks/real/33_totals_with_gaps.toml")),
    ("34_sort_the_papers.toml", include_str!("../tasks/real/34_sort_the_papers.toml")),
    ("35_three_things_tonight.toml", include_str!("../tasks/real/35_three_things_tonight.toml")),
];

/// Every file in `tasks/long`, listed by the build script.
const BUILTIN_LONG_TASK_SOURCES: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/long_tasks.rs"));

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

/// Load the realistic tasks, whose results a hidden script checks.
pub fn builtin_real_tasks() -> Result<Vec<TaskSpec>, String> {
    load_embedded(BUILTIN_REAL_TASK_SOURCES)
}

/// Load the long tasks: realistic work that takes up to half an hour. The folder decides the
/// level, whatever the file says.
pub fn builtin_long_tasks() -> Result<Vec<TaskSpec>, String> {
    load_long(BUILTIN_LONG_TASK_SOURCES)
}

fn load_long(sources: &[(&str, &str)]) -> Result<Vec<TaskSpec>, String> {
    let mut tasks = load_embedded(sources)?;
    for task in &mut tasks {
        task.level = TaskLevel::Long;
        validate_task(task)?;
    }
    Ok(tasks)
}

/// Load built-in evaluation tasks matching `level`. `all` is the basic and the hard set.
pub fn builtin_tasks_for_level(level: LevelFilter) -> Result<Vec<TaskSpec>, String> {
    match level {
        LevelFilter::Basic => builtin_tasks(),
        LevelFilter::Hard => builtin_hard_tasks(),
        LevelFilter::Real => builtin_real_tasks(),
        LevelFilter::Long => builtin_long_tasks(),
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

#[cfg(test)]
mod tests {
    use super::*;

    const TASK: &str = r#"
id = "long_one"
level = "real"
group = "long_job"
title = "A long job"
prompt = "Do it"
timeout_secs = 1800
max_steps = 400
verify = "true"
"#;

    #[test]
    fn the_folder_makes_a_task_long_and_its_limits_hold() {
        let long = load_long(&[("40_long_one.toml", TASK)]).unwrap();
        assert_eq!((long[0].level, long[0].timeout_secs, long[0].max_steps), (TaskLevel::Long, 1800, Some(400)));
        for (allowed, too_much) in [("timeout_secs = 1800", "timeout_secs = 1801"), ("max_steps = 400", "max_steps = 401")] {
            let task = TASK.replace(allowed, too_much);
            let error = load_long(&[("40_long_one.toml", &task)]).unwrap_err();
            assert!(error.contains("long_one") && error.contains("1800 seconds and 400 steps"), "{error}");
        }
        let twice = load_long(&[("40_long_one.toml", TASK), ("41_again.toml", TASK)]).unwrap_err();
        assert!(twice.contains("duplicate") && twice.contains("41_again.toml"), "{twice}");
    }

    #[test]
    fn every_file_in_the_long_folder_is_a_task_of_that_level_only() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tasks/long");
        let mut files: Vec<String> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with(".toml"))
            .collect();
        files.sort();
        let listed: Vec<&str> = BUILTIN_LONG_TASK_SOURCES.iter().map(|(name, _)| *name).collect();
        assert_eq!(listed, files);

        let long = builtin_tasks_for_level(LevelFilter::Long).unwrap();
        assert_eq!(long.len(), files.len());
        assert!(!long.is_empty() && long.iter().all(|t| t.level == TaskLevel::Long && t.verify.is_some()));
        assert!(LevelFilter::Long.matches(TaskLevel::Long) && !LevelFilter::All.matches(TaskLevel::Long));
        for level in [LevelFilter::All, LevelFilter::Real] {
            let others = builtin_tasks_for_level(level).unwrap();
            assert!(others.iter().all(|t| long.iter().all(|l| l.id != t.id)), "{level:?}");
        }
    }
}
