//! Runs one chat turn through the harness over the configured model lanes.
#![forbid(unsafe_code)]

mod budget;
pub mod context_store;
pub mod event;
mod failure;
pub mod lane_model;
pub mod phrases;
pub mod roles;
pub mod runner;
pub mod skills;

pub use context_store::{ContextWindowStore, CONTEXT_WINDOWS_FILENAME};
pub use event::{LaneEvent, TurnEvent};
pub use lane_model::{
    lane_to_model, normalize_tool_schema_for_openai, BuiltLaneModel, LaneModelError,
    LaneModelOptions,
};
pub use phrases::{tool_finish_phrase, tool_start_phrase, url_host_only};
pub use roles::{
    backup_model_readonly_notice, effective_role, filter_tools_for_role, tools_for_role, ToolRole,
    TurnNotice, NOTICE_KIND_BACKUP_MODEL,
};
pub use runner::{run_turn, LaneFailure, SkippedCliLane, TurnError, TurnOutcome, TurnRequest};
pub use skills::{SkillReader, SkillSource};
