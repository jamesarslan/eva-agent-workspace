//! Chooses a model lane for each request and moves to the next when one fails.
#![forbid(unsafe_code)]

mod effort;
mod env;
mod google_files;
mod google_key;
mod google_sign_in;
mod own_keys;
mod router;
mod schema;
mod thinking;
mod types;

pub use effort::{
    account_effort_levels, clamp_effort, effort_name, gemini_effort_levels, gemini_own_level, is_own_server, openai_effort,
    openai_effort_levels, service_name, weaker_effort, EFFORT_LEVELS,
};
pub use env::{
    cli_timeout_message, Clock, CommandOutput, CommandRunner, HttpClient, HttpError, StdCommandRunner, SystemClock,
    UreqHttpClient,
};
pub use google_files::{
    clean_path_text, clear_gcloud_service_account_overrides, default_home, expand_path_if_tilde,
    expand_user_path, file_too_open_warning, inspect_service_account_at_path,
    inspect_service_account_file, looks_like_path, prefer_lasting_google_lanes,
    read_api_key_at_path, read_api_key_file, windows_acl_readable_by_others, ServiceAccountMeta,
    GCLOUD_CREDENTIAL_OVERRIDE_ENV, GCLOUD_MISSING_FOR_SERVICE_ACCOUNT,
    GCLOUD_SERVICE_ACCOUNT_OVERRIDE_ENVS, GCLOUD_SERVICE_ACCOUNT_TOKEN_FAILED,
};
pub use google_sign_in::{
    cached_google_credentials, gcloud_adc_exists, personal_gcloud_adc_exists, GCLOUD_KEEPS_NO_LOG,
};
pub use google_key::{
    google_key_place, google_key_problem, ApiKey, GOOGLE_KEY_HEADER, GOOGLE_KEY_MISSING, GOOGLE_KEY_NOT_ALLOWED, GOOGLE_KEY_REFUSED,
    GOOGLE_MODEL_NOT_GIVEN,
};
pub use own_keys::{keep_from_commands, own_key, own_key_names, own_key_values, take_own_keys, with_own_keys, without_own_keys};
pub use router::{openai_chat_completions_url, AskSignIn, Router, LOOKS_AGAIN};
pub use schema::normalize_tool_schema_for_openai;
pub use thinking::{has_lone_closing_tag, strip_thinking, ThinkingStreamFilter};
pub use types::{
    google_needs_sign_in, no_progress, offline_reply_text, EndpointHealth, HostedLaneConfig, Lane, LaneKind,
    LaneLimits, MessagesReply, MessagesUsage, ModelPurpose, Progress, ProviderKind, RouteRequest, RouterReply,
    DEFAULT_MAX_OUTPUT_TOKENS, DEFAULT_MESSAGES_ANTHROPIC_VERSION, DEFAULT_SILENCE_TIMEOUT_SECS,
    DEFAULT_THINKING_HEADROOM_TOKENS, DEFAULT_THINKING_LEVEL, GOOGLE_SIGN_IN_STEP, OFFLINE_PROGRESS_TEXT,
    RETHINK_PROGRESS_TEXT,
};
