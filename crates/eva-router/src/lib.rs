//! Chooses a model lane for each request and moves to the next when one fails.
#![forbid(unsafe_code)]

mod env;
mod router;
mod schema;
mod thinking;
mod types;

pub use env::{
    cli_timeout_message, Clock, CommandOutput, CommandRunner, HttpClient, HttpError, StdCommandRunner, SystemClock,
    UreqHttpClient,
};
pub use router::Router;
pub use schema::normalize_tool_schema_for_openai;
pub use thinking::{has_lone_closing_tag, strip_thinking, ThinkingStreamFilter};
pub use types::{
    no_progress, offline_reply_text, EndpointHealth, HostedLaneConfig, Lane, LaneKind, LaneLimits, MessagesReply,
    MessagesUsage, ModelPurpose, Progress, ProviderKind, RouteRequest, RouterReply, DEFAULT_MAX_OUTPUT_TOKENS,
    DEFAULT_MESSAGES_ANTHROPIC_VERSION, DEFAULT_THINKING_HEADROOM_TOKENS, DEFAULT_THINKING_LEVEL,
    OFFLINE_PROGRESS_TEXT, RETHINK_PROGRESS_TEXT,
};
