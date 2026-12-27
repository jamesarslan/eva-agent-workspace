//! Runs one chat turn through the harness over the configured model lanes.
#![forbid(unsafe_code)]

pub mod context_store;
pub mod effort;
pub mod event;
mod facts;
mod failure;
mod fitted;
pub mod gauges;
pub mod google_key;
mod images;
mod pdfs;
mod sent;
pub mod lane_model;
pub mod phrases;
mod plain;
pub mod plan;
pub mod plan_usage;
pub mod prices;
pub mod roles;
pub mod runner;
pub mod skills;
mod window;
mod wrappers;

pub use context_store::{ask_server, known_thinking, ContextWindowStore, Place, WindowProbe, CONTEXT_WINDOWS_FILENAME};
pub use effort::{decide_effort, effort_on_own_server, hosted_effort, learn_chatgpt_models, offered_levels, on_own_server, own_level, preferred_effort, Effort, EffortSource};
pub use eva_endpoints::{read_facts, ModelFacts, Thinking};
pub use facts::{
    ensure_facts, ensure_openrouter_prices, keep_facts_in, lane_levels, lane_price, learn_facts, listed_models, model_facts, service_effort, service_levels, takes_pictures, takes_video,
    usual_context, CHATGPT, MODEL_FACTS_FILENAME,
};
pub use event::{LaneEvent, TurnEvent};
pub use failure::{about_the_account, unfinished, Later, PersonRepair, GOOGLE_SIGN_IN_NOTICE};
pub use gauges::{Gauges, LiveMeter, Meter, Of};
pub use fitted::{prepare_lane, ReadyLane};
pub use eva_model_codex as codex;
pub use eva_model_vertex::VideoLook;
pub use images::{refusal, refused as refused_images, CANNOT_SEE};
pub use eva_files::pdf_text_path;
pub use pdfs::{takes_pdf, WithFiles};
pub use eva_harness::{Cancel, CancelRef, FROM_EVA, TURN_STOPPED_BY_PERSON};
pub use sent::{message_with_files, sent_files, typed, PIPED};
pub use lane_model::{
    codex_sign_in, lane_to_model, normalize_tool_schema_for_openai, BuiltLaneModel, LaneModelError,
    LaneModelOptions,
};
pub use plain::ask_sign_in;
pub use phrases::{tool_finish_phrase, tool_start_phrase, url_host_only};
pub use roles::{
    backup_model_readonly_notice, effective_role, filter_tools_for_role, tools_for_role, ToolRole,
    TurnNotice, NOTICE_KIND_BACKUP_MODEL,
};
pub use runner::{run_turn, run_turn_with_steering, LaneFailure, SkippedCliLane, TurnError, TurnOutcome, TurnRequest};
pub use skills::{SkillReader, SkillSource};
pub use window::{Context, Window, WindowSource, AUTOMATIC_LIMIT, OWN_SERVER_ASSUMED_NOTICE};
