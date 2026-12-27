//! First-time setup as a plan that can be shown, applied and undone.
#![forbid(unsafe_code)]

pub mod first_start;
pub mod host;
pub mod plan;
pub mod service;
pub mod units;
pub mod windows_app;

#[cfg(test)]
mod tests;

pub use first_start::{expect_first_open, first_open_done, first_open_is_due, is_new, own_page};
pub use host::{CommandOutput, Platform, RealHost, SetupHost};
pub use plan::{
    apply, available_harnesses, pick_local_model, plan_setup, plan_uninstall, ApplyReport,
    PlanStep, SetupOptions, SetupPlan, StepAction, StepId, StepOutcome, StepResult,
    UninstallOptions, CONFIG_FILE_NAME, TOKEN_ENV_KEY, TOKEN_FILE_NAME,
};
pub use service::{
    autostart_kind, autostart_status_for, is_autostart_registered, is_autostart_registered_for, own_data_dir,
    system_service_follow_command, system_service_follow_command_for, system_service_logs,
    system_service_logs_for, system_service_restart, system_service_restart_for,
    system_service_start, system_service_start_for, system_service_stop, system_service_stop_for,
    AutostartStatus,
};
pub use units::{
    data_dir_suffix, derived_launchd_label, derived_systemd_unit_name, derived_windows_task_name,
    launchd_plist_path, launchd_plist_path_for, normalize_path_str, parse_launchd_plist_target,
    parse_systemd_unit_target, parse_windows_task_target, paths_match, render_config_with_options,
    render_default_config, render_default_config_on_port, render_launchd_plist,
    render_launchd_plist_with_label, render_systemd_unit, systemd_unit_path,
    systemd_unit_path_for, windows_create_task_args, windows_create_task_args_for,
    windows_delete_task_args, windows_delete_task_args_for, windows_end_task_args,
    windows_end_task_args_for, windows_query_task_args, windows_query_task_args_for,
    windows_query_task_verbose_args_for, windows_run_task_args, windows_run_task_args_for,
    windows_task_tr, ChatEngineChoice, FreehandConfigOptions, FreehandDetection, HarnessOption,
    LocalModelChoice, UnitTarget, DEFAULT_BIND_HOST, DEFAULT_BIND_PORT, LAUNCHD_LABEL,
    PORT_SEARCH_LIMIT, SYSTEMD_UNIT_NAME, WINDOWS_TASK_NAME,
};
