use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::google_key::ApiKey;
use crate::effort::{clamp_effort, gemini_effort_levels, openai_effort, openai_effort_levels};

/// Output budget for chat turns: room for the answer text itself.
pub const DEFAULT_MAX_OUTPUT_TOKENS: u32 = 2048;

/// Default thinking headroom added to Vertex `maxOutputTokens` on top of the answer budget.
pub const DEFAULT_THINKING_HEADROOM_TOKENS: u32 = 6144;

/// Default thinking level for Vertex lanes.
pub const DEFAULT_THINKING_LEVEL: &str = "low";

/// Default silence timeout in seconds while waiting for model output.
pub const DEFAULT_SILENCE_TIMEOUT_SECS: u64 = 600;

/// Default `anthropic-version` header sent to Messages API endpoints.
pub const DEFAULT_MESSAGES_ANTHROPIC_VERSION: &str = "2023-06-01";

/// Progress text when no configured model can be reached.
pub const OFFLINE_PROGRESS_TEXT: &str = "No model is reachable right now";

/// Progress text when a model is asked again because its thinking left no room for the answer.
pub const RETHINK_PROGRESS_TEXT: &str = "The model reached its response limit. Retrying with shorter thinking.";

/// What to do when Google's own tool has no usable sign-in. It may be the first one.
pub const GOOGLE_SIGN_IN_STEP: &str = "Sign in on this computer: gcloud auth application-default login";

/// Whether the error text of Google's `gcloud` command means that the person has to sign in,
/// for the first time or again.
pub fn google_needs_sign_in(stderr: &str) -> bool {
    let low = stderr.to_ascii_lowercase();
    [
        "invalid_rapt",
        "invalid_grant",
        "reauth",
        "expired",
        "unauthenticated",
        "login",
        "could not automatically determine credentials",
        "default credentials were not found",
        "could not find default credentials",
        "default credentials are not available",
    ]
    .iter()
    .any(|sign| low.contains(sign))
}

/// Plain reply when no configured model can be reached.
pub fn offline_reply_text(dot_name: &str, adc_needs_reauth: bool) -> String {
    if adc_needs_reauth {
        format!(
            "{dot_name} could not reach any configured model right now. Google needs a sign-in on this computer, and no backup model answered. Sign in or start a local model, then try again."
        )
    } else {
        format!(
            "{dot_name} could not reach any configured model right now. Check that your model server is running or your sign-in is active, then try again."
        )
    }
}

/// Turn-progress sink `(stage, human text, model id)`.
pub type Progress<'a> = &'a dyn Fn(&str, &str, Option<&str>);

/// No-op progress sink for callers that do not stream status events.
pub fn no_progress(_stage: &str, _text: &str, _model: Option<&str>) {}

/// What kind of work a model call is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPurpose {
    /// Deep orchestration, architecture, synthesis.
    Reasoning,
    /// Fast triage, tool loops, drafts, watchers.
    FastTool,
    /// Telegraphic memory compression and gatekeeping.
    Compaction,
}

/// Limits applied to requests sent to a lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaneLimits {
    pub timeout_secs: u64,
    /// Optional per-lane output token budget; when `None`, the request's `max_tokens` is used.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Extra output tokens added for thinking on top of the answer budget (Vertex).
    #[serde(default)]
    pub thinking_headroom_tokens: u32,
    /// Effort level (`"low"` to `"max"`, or `""` for the model's default). Requests send the
    /// nearest level the model accepts; see [`crate::clamp_effort`].
    #[serde(default)]
    pub thinking_level: String,
}

impl Default for LaneLimits {
    fn default() -> Self {
        Self {
            timeout_secs: DEFAULT_SILENCE_TIMEOUT_SECS,
            max_output_tokens: None,
            thinking_headroom_tokens: 0,
            thinking_level: String::new(),
        }
    }
}

/// Backend protocol for a lane.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaneKind {
    /// Google Vertex Gemini using the machine's `gcloud` ADC sign-in, a service account JSON file,
    /// or an API key.
    Vertex {
        project_id: String,
        location: String,
        model: String,
        fast_model: String,
        /// `Some` when this lane signs in with a key and never with `gcloud`. An empty key is one
        /// that is not there yet. Never written out.
        #[serde(skip)]
        api_key: Option<ApiKey>,
        /// `Some` when this lane signs in with a service account JSON file passed only to `gcloud`
        /// via `GOOGLE_APPLICATION_CREDENTIALS` on that single child process.
        #[serde(skip)]
        credentials_file: Option<PathBuf>,
    },
    /// OpenAI-compatible HTTP chat completions server.
    OpenAi {
        base_url: String,
        model: String,
        #[serde(default)]
        api_key: String,
        /// The service that answers when `base_url` is Eva's own relay to it. Empty when
        /// `base_url` is the service.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        service: String,
    },
    /// A ChatGPT plan, asked through the Codex program that is signed in to it. Only Eva Native
    /// uses it, because a request is a conversation with tools.
    Codex {
        #[serde(default = "codex_program")]
        bin: String,
        /// The folder of an account that Eva keeps apart from the usual sign-in. Empty for that one.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        home: String,
        /// Empty for the model that Codex itself would use.
        #[serde(default)]
        model: String,
    },
    /// A ChatGPT plan, asked at OpenAI with Eva's own sign-in. Only Eva Native uses it, too.
    ChatGpt {
        /// The folder that holds Eva's ChatGPT sign-ins.
        folder: String,
        /// The sign-in, by the name that Eva gave it.
        account: String,
        /// Empty for the first model that OpenAI lists for this plan.
        #[serde(default)]
        model: String,
    },
    /// Command-line model tool run as a subprocess with prompt on stdin.
    Cli {
        bin: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        preset: String,
        #[serde(default)]
        probe_bin: String,
    },
}

fn codex_program() -> String {
    "codex".into()
}

impl fmt::Debug for LaneKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaneKind::Vertex {
                project_id,
                location,
                model,
                fast_model,
                api_key,
                credentials_file,
            } => f
                .debug_struct("Vertex")
                .field("project_id", project_id)
                .field("location", location)
                .field("model", model)
                .field("fast_model", fast_model)
                .field("api_key", api_key)
                .field("credentials_file", &credentials_file.as_ref().map(|_| "[REDACTED]"))
                .finish(),
            LaneKind::OpenAi { base_url, model, api_key, service } => f
                .debug_struct("OpenAi")
                .field("base_url", base_url)
                .field("model", model)
                .field("api_key", &if api_key.is_empty() { "" } else { "[REDACTED]" })
                .field("service", service)
                .finish(),
            LaneKind::Codex { bin, home, model } => f
                .debug_struct("Codex")
                .field("bin", bin)
                .field("home", home)
                .field("model", model)
                .finish(),
            LaneKind::ChatGpt { folder, account, model } => f
                .debug_struct("ChatGpt")
                .field("folder", folder)
                .field("account", account)
                .field("model", model)
                .finish(),
            LaneKind::Cli { bin, args, preset, probe_bin } => f
                .debug_struct("Cli")
                .field("bin", bin)
                .field("args", args)
                .field("preset", preset)
                .field("probe_bin", probe_bin)
                .finish(),
        }
    }
}

impl LaneKind {
    /// The address whose rules apply to a request, such as the effort levels it takes. Empty for
    /// a lane that is not an OpenAI-compatible server.
    pub fn service_url(&self) -> &str {
        match self {
            LaneKind::OpenAi { base_url, service, .. } if service.is_empty() => base_url,
            LaneKind::OpenAi { service, .. } => service,
            LaneKind::Vertex { .. } | LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } | LaneKind::Cli { .. } => "",
        }
    }

    /// Whether a Google lane has what its sign-in needs: a project, or an API key.
    pub fn can_ask_google(&self) -> bool {
        match self {
            LaneKind::Vertex { api_key: Some(key), .. } => !key.is_empty(),
            LaneKind::Vertex { credentials_file: Some(path), project_id, .. } => {
                !path.as_os_str().is_empty() && !project_id.trim().is_empty()
            }
            LaneKind::Vertex { project_id, .. } => !project_id.trim().is_empty(),
            _ => false,
        }
    }

    /// Whether this is a Google lane that signs in with an API key.
    pub fn has_google_key(&self) -> bool {
        matches!(self, LaneKind::Vertex { api_key: Some(_), .. })
    }

    /// Whether this is a Google lane that signs in with a service account JSON file.
    pub fn has_google_credentials_file(&self) -> bool {
        matches!(self, LaneKind::Vertex { credentials_file: Some(_), .. })
    }

    /// Whether this lane uses an API key or service account independently of personal sign-in.
    pub fn has_lasting_google_auth(&self) -> bool {
        self.has_google_key() || self.has_google_credentials_file()
    }

    /// Sensible default context window in tokens for this lane protocol.
    pub fn default_context_window(&self) -> u32 {
        match self {
            LaneKind::Vertex { .. } => ProviderKind::Vertex.default_context_window(),
            LaneKind::OpenAi { .. } => ProviderKind::OpenAi.default_context_window(),
            LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } => 258_400,
            LaneKind::Cli { .. } => 128_000,
        }
    }
}

/// Hosted or local provider kind for a model connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProviderKind {
    /// OpenAI-compatible HTTP chat completions server.
    #[default]
    #[serde(rename = "openai", alias = "open_ai", alias = "openai-compatible")]
    OpenAi,
    /// Google Vertex Gemini.
    #[serde(rename = "vertex")]
    Vertex,
    /// Hosted service speaking the Messages API (`POST /v1/messages`).
    #[serde(rename = "messages", alias = "anthropic-messages", alias = "anthropic_messages")]
    Messages,
    /// Local or remote Ollama server.
    #[serde(rename = "ollama")]
    Ollama,
    /// OpenRouter hosted gateway.
    #[serde(rename = "openrouter", alias = "open_router")]
    OpenRouter,
}

impl ProviderKind {
    /// Sensible default context window in tokens for this provider kind.
    pub fn default_context_window(&self) -> u32 {
        match self {
            ProviderKind::Messages => 200_000,
            ProviderKind::Vertex => 1_000_000,
            ProviderKind::OpenAi | ProviderKind::OpenRouter => 128_000,
            ProviderKind::Ollama => 32_768,
        }
    }
}

fn default_enabled() -> bool {
    true
}

fn default_timeout_secs() -> u64 {
    DEFAULT_SILENCE_TIMEOUT_SECS
}

/// Connection configuration for a hosted or local model lane with optional
/// per-connection context window override.
///
/// All optional fields use `#[serde(default)]` so existing configs parse identically.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostedLaneConfig {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub kind: ProviderKind,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    /// Optional per-connection context window size in tokens (e.g. `128000`, `200000`).
    #[serde(default)]
    pub context_window: Option<u32>,
    /// Optional per-lane output token budget.
    #[serde(default)]
    pub max_output_tokens: Option<u32>,
    /// Request timeout in seconds (`0` uses the default).
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// When true, callers treat answers from this lane as read-only / safe-degrade.
    #[serde(default)]
    pub read_only: bool,
}

impl Default for HostedLaneConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            label: String::new(),
            enabled: true,
            kind: ProviderKind::OpenAi,
            base_url: String::new(),
            model: String::new(),
            api_key: String::new(),
            context_window: None,
            max_output_tokens: None,
            timeout_secs: default_timeout_secs(),
            read_only: false,
        }
    }
}

impl HostedLaneConfig {
    /// Effective context window in tokens: configured `context_window` (when > 0)
    /// or the provider kind's default.
    pub fn effective_context_window(&self) -> u32 {
        self.context_window
            .filter(|&w| w > 0)
            .unwrap_or_else(|| self.kind.default_context_window())
    }

    /// Effective answer token budget clamped to `effective_context_window()`.
    pub fn effective_max_tokens(&self, request_max_tokens: u32) -> u32 {
        let requested = self.max_output_tokens.unwrap_or(request_max_tokens);
        requested.min(self.effective_context_window())
    }

    /// Display label, falling back to `fallback` when `self.label` is blank.
    pub fn display_label<'a>(&'a self, fallback: &'a str) -> &'a str {
        let t = self.label.trim();
        if t.is_empty() { fallback } else { t }
    }
}

/// Token usage reported by a Messages API response.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagesUsage {
    #[serde(default)]
    pub input_tokens: u32,
    #[serde(default)]
    pub output_tokens: u32,
}

/// Parsed response from a Messages API (`POST /v1/messages`) call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessagesReply {
    pub model: String,
    pub content: String,
    pub usage: MessagesUsage,
    pub stop_reason: Option<String>,
}

/// One configurable model lane in the router's ordered failover chain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    /// Stable identifier reported in `RouterReply::tier_used` and `EndpointHealth::tier`.
    pub id: String,
    /// Human-readable label shown in progress events and health views.
    pub label: String,
    /// Whether this lane is active.
    pub enabled: bool,
    /// Backend protocol and connection details.
    pub kind: LaneKind,
    /// Purposes this lane serves. Empty means all purposes.
    #[serde(default)]
    pub purposes: Vec<ModelPurpose>,
    /// Timeout, output budget, and thinking limits.
    #[serde(default)]
    pub limits: LaneLimits,
    /// When true, callers should treat answers from this lane as read-only / safe-degrade.
    #[serde(default)]
    pub read_only: bool,
}

impl Lane {
    /// Whether this lane accepts a request with `purpose`.
    pub fn matches_purpose(&self, purpose: ModelPurpose) -> bool {
        self.purposes.is_empty() || self.purposes.contains(&purpose)
    }

    /// Display label, falling back to `fallback` when `self.label` is blank.
    pub fn display_label<'a>(&'a self, fallback: &'a str) -> &'a str {
        let t = self.label.trim();
        if t.is_empty() { fallback } else { t }
    }

    /// The effort levels this lane's model or service is known to take. Empty when Eva knows none.
    pub fn effort_levels(&self) -> &'static [&'static str] {
        match &self.kind {
            LaneKind::Vertex { model, .. } => gemini_effort_levels(model),
            LaneKind::OpenAi { .. } => openai_effort_levels(self.kind.service_url()),
            // OpenAI says it for each model of a plan.
            LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } | LaneKind::Cli { .. } => &[],
        }
    }

    /// The effort a request on this lane carries, or empty for the model's own default.
    pub fn effort(&self) -> String {
        match &self.kind {
            LaneKind::Vertex { model, .. } => {
                clamp_effort(gemini_effort_levels(model), &self.limits.thinking_level).to_string()
            }
            LaneKind::OpenAi { .. } => {
                openai_effort(self.kind.service_url(), &self.limits.thinking_level).unwrap_or_default()
            }
            LaneKind::Codex { .. } | LaneKind::ChatGpt { .. } => self.limits.thinking_level.trim().to_string(),
            LaneKind::Cli { .. } => String::new(),
        }
    }

    /// Effective answer token budget for this lane given a request budget.
    pub fn effective_max_tokens(&self, request_max_tokens: u32) -> u32 {
        self.limits.max_output_tokens.unwrap_or(request_max_tokens)
    }

    /// Effective context window in tokens for this lane.
    pub fn effective_context_window(&self) -> u32 {
        self.kind.default_context_window()
    }
}

/// Input to [`crate::Router::chat`].
#[derive(Clone, Copy, Debug)]
pub struct RouteRequest<'a> {
    pub dot_name: &'a str,
    pub purpose: ModelPurpose,
    pub system_prompt: &'a str,
    pub history: &'a [(String, String)],
    pub user_msg: &'a str,
    pub max_tokens: u32,
}

/// Result returned by [`crate::Router::chat`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouterReply {
    pub model_used: String,
    pub tier_used: String,
    pub lane_label: String,
    pub read_only: bool,
    pub content: String,
    pub adc_needs_reauth: bool,
}

/// Health probe result for one configured lane.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EndpointHealth {
    pub tier: String,
    pub label: String,
    pub base_url: String,
    pub model: String,
    pub enabled: bool,
    pub reachable: bool,
    pub needs_reauth: bool,
    pub detail: String,
    /// The one thing to do next while the lane does not answer. Empty when there is nothing to do.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next_step: String,
    pub available_models: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_limits_and_hosted_lane_config_default_to_600s_and_preserve_overrides() {
        assert_eq!(LaneLimits::default().timeout_secs, 600);
        assert_eq!(HostedLaneConfig::default().timeout_secs, 600);

        let defaulted: HostedLaneConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(defaulted.timeout_secs, 600);

        let shorter: HostedLaneConfig = serde_json::from_str(r#"{"timeout_secs":45}"#).unwrap();
        assert_eq!(shorter.timeout_secs, 45);

        let longer: HostedLaneConfig = serde_json::from_str(r#"{"timeout_secs":900}"#).unwrap();
        assert_eq!(longer.timeout_secs, 900);
    }
}
