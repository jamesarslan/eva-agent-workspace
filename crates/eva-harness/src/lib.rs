//! Eva's own agent harness: the loop that lets a model work on a task with tools.
#![forbid(unsafe_code)]

pub mod approval;
pub mod context;
pub mod error;
pub mod event;
pub mod harness;
pub mod instructions;
pub(crate) mod line_numbers;
pub mod message;
pub mod model;
pub mod phrases;
pub mod schema;
pub mod session;
pub mod skills;
pub mod tool;
pub mod tools;
pub mod workspace;

pub use approval::{
    ApprovalDecision, ApprovalGate, ApprovalOutcome, ApprovalPolicy, ApprovalRequest, ToolKind,
};
pub use context::{
    build_model_view, is_context_too_long, ContextBudget, TokenEstimator,
    DEFAULT_COMPACT_AT_RATIO, DEFAULT_RESERVE_FOR_REPLY, DEFAULT_WINDOW_TOKENS,
};
pub use error::HarnessError;
pub use event::{CompactionAction, HarnessEvent, StopReason};
pub use harness::{EmptyAnswerReason, Harness, HarnessConfig, TurnResult, DEFAULT_MAX_DECLINES};
pub use instructions::{
    render_instructions, render_instructions_for, PromptSize, COMPACT_WINDOW_MAX,
    READ_ONLY_INSTRUCTIONS, STANDARD_WINDOW_MAX,
};
pub use message::{FinishReason, Message, ModelReply, ToolCall, Usage};
pub use model::{Model, OpenAiClient, OpenAiConfig};
pub use phrases::{tool_action_phrase, tool_finish_phrase, tool_start_phrase};
pub use session::{
    find_latest_session, list_sessions, Session, SessionInfo, SessionRecord, SessionSummary,
};
pub use skills::{SkillMeta, SkillRegistry};
pub use tool::{default_tools, Tool, ToolContext, ToolOutput, ToolSpec};
pub use workspace::Workspace;
