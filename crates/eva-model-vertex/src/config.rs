//! Configuration and endpoint URL validation for Vertex AI Gemini models.

use std::net::Ipv6Addr;
use std::time::Duration;

use eva_router::google_key_place;

use crate::auth::{SignInKind, RELAY_KEY_ENV};
use crate::error::VertexError;

/// Default Vertex AI location (`global` uses `https://aiplatform.googleapis.com`).
pub const DEFAULT_LOCATION: &str = "global";

const GOOGLE_HOST: &str = "aiplatform.googleapis.com";

/// Default token budget reserved for the model's visible answer.
pub const DEFAULT_ANSWER_BUDGET_TOKENS: u32 = 4096;

/// Default extra output room for the model's thinking (Vertex counts thinking against
/// `maxOutputTokens`).
pub const DEFAULT_THINKING_ROOM_TOKENS: u32 = 8192;

/// How long Vertex may stay silent, in seconds, before the request ends. Unless a model shows its
/// work, Google sends nothing while it thinks or writes a long tool call. With all the output of
/// [`OUTPUT_LIMIT`] that takes several minutes.
pub const DEFAULT_TIMEOUT_SECS: u64 = eva_router::DEFAULT_SILENCE_TIMEOUT_SECS;

/// The most tokens one streamed answer of a [`GEMINI_MODELS`] model can have, thinking included.
pub const OUTPUT_LIMIT: u32 = 65_536;

/// Gemini models whose page at Google gives a window of 1,048,576 tokens and an output of
/// [`OUTPUT_LIMIT`].
const GEMINI_MODELS: &[&str] = &[
    "gemini-4-carbon",
    "gemini-4-hydrogen",
    "gemini-4-neon",
    "gemini-helium",
    "gemini-3.8-flash",
    "gemini-3.6-flash",
    "gemini-3.5-flash-lite",
    "gemini-3.1-pro-preview",
    "gemini-3.1-flash-lite",
    "gemini-3-flash-preview",
    "gemini-2.5-pro",
    "gemini-2.5-flash",
];

/// The models that every sign-in to Vertex AI offers at once, the one to begin with first.
pub const GEMINI_CHOICES: [&str; 3] = ["gemini-4-neon", "gemini-4-carbon", "gemini-4-hydrogen"];

/// Whether Eva ships the limits of `model`. It may be written as `google/NAME` or `NAME@VERSION`.
pub fn is_listed(model: &str) -> bool {
    let id = model.trim().rsplit('/').next().unwrap_or_default().split('@').next().unwrap_or_default();
    GEMINI_MODELS.contains(&id)
}

/// Whether Google charges more for all of a request above 200,000 tokens. The other listed models
/// have one price for every length.
pub fn costs_more_when_long(model: &str) -> bool {
    ["gemini-3.1-pro", "gemini-2.5-pro"].iter().any(|name| model.contains(name))
}

/// Whether `model` can send its thoughts and its tool calls while it writes them. Every listed one
/// from Gemini 3 on took both settings.
fn shows_work(model: &str) -> bool {
    is_listed(model) && !model.contains("gemini-2.")
}

/// How hard a Gemini thinking model thinks before answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThinkingLevel {
    /// Omit `thinkingConfig` and let the model use its own default.
    #[default]
    Default,
    /// Low thinking effort.
    Low,
    /// Medium thinking effort.
    Medium,
    /// High thinking effort.
    High,
    /// Extra-high thinking effort (for models such as Gemini 4 Neon).
    XHigh,
    /// Maximum thinking effort.
    Max,
}

impl ThinkingLevel {
    /// Parse a user-facing thinking level (`""`, `"default"`, `"low"`, `"medium"`, `"high"`, `"xhigh"`, or `"max"`).
    pub fn parse(raw: &str) -> Result<Self, VertexError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "default" => Ok(ThinkingLevel::Default),
            "low" => Ok(ThinkingLevel::Low),
            "medium" => Ok(ThinkingLevel::Medium),
            "high" => Ok(ThinkingLevel::High),
            "xhigh" => Ok(ThinkingLevel::XHigh),
            "max" => Ok(ThinkingLevel::Max),
            other => Err(VertexError::Config(format!(
                "Invalid thinking level `{other}`; expected low, medium, high, xhigh, max, or empty for the model default."
            ))),
        }
    }

    /// API wire value for `generationConfig.thinkingConfig.thinkingLevel`, or `None` for
    /// the model's own default.
    pub fn as_api_str(self) -> Option<&'static str> {
        match self {
            ThinkingLevel::Default => None,
            ThinkingLevel::Low => Some("low"),
            ThinkingLevel::Medium => Some("medium"),
            ThinkingLevel::High => Some("high"),
            ThinkingLevel::XHigh => Some("xhigh"),
            ThinkingLevel::Max => Some("max"),
        }
    }

    /// The level to send to `model`: this one, or the nearest weaker level it accepts. Models
    /// that take no level get their own default.
    pub fn clamp_for(self, model: &str) -> Self {
        let levels = eva_router::gemini_effort_levels(model);
        let accepted = eva_router::clamp_effort(levels, self.as_api_str().unwrap_or_default());
        Self::parse(accepted).unwrap_or_default()
    }
}

/// How the model looks at a video of a request. The default is one picture a second with the sound.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoLook {
    /// Only this part, in seconds. The model still names times of the whole video.
    pub part: Option<(f64, f64)>,
    pub pictures_per_second: Option<f64>,
    /// Pictures in high resolution, for small text and details.
    pub sharp: bool,
    /// The model looks through the video itself and takes only the moments it needs. For a video of
    /// some minutes this costs far less than every picture, and for a short clip more.
    pub own_choice: bool,
}

/// Settings for [`crate::VertexClient`].
#[derive(Debug, Clone)]
pub struct VertexConfig {
    /// Google Cloud project ID (also sent in `x-goog-user-project`).
    pub project: String,
    /// Vertex AI location, e.g. `"global"` or `"us-central1"`.
    pub location: String,
    /// Publisher model name, supplied by settings or CLI flag.
    pub model: String,
    /// Thinking effort asked for. Requests send [`ThinkingLevel::clamp_for`] the model.
    pub thinking_level: ThinkingLevel,
    /// Token budget for the visible answer. `None` when nobody set one: a listed model may then
    /// use its whole output, another one gets [`DEFAULT_ANSWER_BUDGET_TOKENS`].
    pub answer_budget_tokens: Option<u32>,
    /// Extra output tokens added to the answer budget for model thinking.
    pub thinking_room_tokens: u32,
    /// Optional sampling temperature.
    pub temperature: Option<f32>,
    /// How long Vertex may send nothing. A long answer that keeps coming never runs into it.
    pub timeout: Duration,
    /// Optional base URL override (HTTPS only, except loopback for tests).
    pub base_url: Option<String>,
    pub video: VideoLook,
    /// Ask for each tool call in one piece, also when the model could send it as it writes.
    pub whole_calls: bool,
}

impl Default for VertexConfig {
    fn default() -> Self {
        Self {
            project: String::new(),
            location: DEFAULT_LOCATION.to_string(),
            model: String::new(),
            thinking_level: ThinkingLevel::default(),
            answer_budget_tokens: None,
            thinking_room_tokens: DEFAULT_THINKING_ROOM_TOKENS,
            temperature: None,
            timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            base_url: None,
            video: VideoLook::default(),
            whole_calls: false,
        }
    }
}

impl VertexConfig {
    /// Create a configuration for a Google Cloud project and Vertex model using sensible defaults.
    pub fn new(project: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            project: project.into(),
            model: model.into(),
            ..Self::default()
        }
    }

    pub fn with_location(mut self, location: impl Into<String>) -> Self {
        self.location = location.into();
        self
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }

    pub fn with_thinking_level(mut self, thinking_level: ThinkingLevel) -> Self {
        self.thinking_level = thinking_level;
        self
    }

    pub fn with_answer_budget_tokens(mut self, tokens: u32) -> Self {
        self.answer_budget_tokens = Some(tokens);
        self
    }

    pub fn with_thinking_room_tokens(mut self, tokens: u32) -> Self {
        self.thinking_room_tokens = tokens;
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_video_look(mut self, video: VideoLook) -> Self {
        self.video = video;
        self
    }

    /// Override the Vertex AI base URL (must be HTTPS, or HTTP on loopback for tests).
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    pub(crate) fn asks_for_thoughts(&self) -> bool {
        shows_work(&self.model)
    }

    pub(crate) fn asks_for_pieces(&self) -> bool {
        shows_work(&self.model) && !self.whole_calls
    }

    /// How long Vertex may send nothing before its first sign of life, and after it.
    pub(crate) fn silence(&self) -> (Duration, Duration) {
        (self.timeout, self.timeout)
    }

    /// Total `maxOutputTokens` sent to Vertex AI: the answer budget and the thinking room, or all
    /// that a listed model can write when no answer budget is set.
    pub fn max_output_tokens(&self) -> u32 {
        match self.answer_budget_tokens {
            None if is_listed(&self.model) => OUTPUT_LIMIT,
            budget => budget.unwrap_or(DEFAULT_ANSWER_BUDGET_TOKENS).saturating_add(self.thinking_room_tokens),
        }
    }

    /// The same request with little thinking and twice the room for it, as far as the model goes.
    pub(crate) fn with_less_thinking(&self) -> Self {
        let answer = self.answer_budget_tokens.unwrap_or(DEFAULT_ANSWER_BUDGET_TOKENS);
        let mut room = self.thinking_room_tokens.saturating_mul(2);
        if is_listed(&self.model) {
            room = room.min(OUTPUT_LIMIT.saturating_sub(answer)).max(self.thinking_room_tokens);
        }
        Self { thinking_level: ThinkingLevel::Low, thinking_room_tokens: room, ..self.clone() }
    }

    /// Build and validate the `:streamGenerateContent?alt=sse` endpoint URL.
    pub fn build_endpoint_url(&self) -> Result<String, VertexError> {
        self.build_endpoint_url_for(SignInKind::Google)
    }

    /// The same for a token of Google or for the key of a relay, which has other rules for `http://`.
    pub(crate) fn build_endpoint_url_for(&self, sign_in: SignInKind) -> Result<String, VertexError> {
        if sign_in == SignInKind::ApiKey {
            return self.build_key_url();
        }
        let is_google_token = sign_in == SignInKind::Google;
        let project = validate_project(&self.project)?;
        let location = validate_segment("location", &self.location)?;
        let model = validate_model(&self.model)?;

        let host = match (&self.base_url, is_google_token) {
            (Some(override_url), _) => validate_base_url(override_url, is_google_token)?,
            (None, true) => {
                if location == "global" {
                    "https://aiplatform.googleapis.com".to_string()
                } else {
                    format!("https://{location}-aiplatform.googleapis.com")
                }
            }
            (None, false) => return Err(missing_relay_address_error()),
        };

        Ok(format!(
            "{host}/v1/projects/{project}/locations/{location}/publishers/google/models/{model}:streamGenerateContent?alt=sse"
        ))
    }

    /// With an API key no project is needed, and the key goes nowhere but to Google.
    fn build_key_url(&self) -> Result<String, VertexError> {
        let model = validate_model(&self.model)?;
        let (google, path) = google_key_place(&self.project, &self.location).map_err(|e| VertexError::Config(e.into()))?;
        let host = match &self.base_url {
            Some(other) => validate_key_url(other)?,
            None => google,
        };
        Ok(format!("{host}/v1/{path}/models/{model}:streamGenerateContent?alt=sse"))
    }
}

/// Another address for an API key: one of Google's own over https, or this computer.
fn validate_key_url(raw: &str) -> Result<String, VertexError> {
    let trimmed = raw.trim().trim_end_matches('/');
    let google = |host: &str| {
        host == GOOGLE_HOST
            || host.strip_suffix(GOOGLE_HOST).and_then(|rest| rest.strip_suffix('-')).is_some_and(|region| {
                !region.is_empty() && region.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            })
    };
    let here = |rest: &str| is_plain_authority(rest) && is_loopback_host(extract_host(rest));
    match trimmed.split_once("://") {
        Some(("https", rest)) if google(rest) || here(rest) => Ok(trimmed.to_string()),
        Some(("http", rest)) if here(rest) => Ok(trimmed.to_string()),
        _ => Err(VertexError::Config(
            "This model signs in with an API key, and Eva sends that only to Google. Remove the other address (--server or EVA_VERTEX_BASE_URL), or choose a model without a key.".into(),
        )),
    }
}

fn validate_project(raw: &str) -> Result<&str, VertexError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VertexError::Config(
            "No Google Cloud project is set; set `project` under `[vertex]` in settings.toml or pass `--project <id>`."
                .to_string(),
        ));
    }
    validate_segment("project", trimmed)
}

fn validate_model(raw: &str) -> Result<&str, VertexError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VertexError::Config(
            "No Vertex model is set; set `model` under `[vertex]` in settings.toml or pass `--model <name>`."
                .to_string(),
        ));
    }
    validate_segment("model", trimmed)
}

fn validate_segment<'a>(field: &str, raw: &'a str) -> Result<&'a str, VertexError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(VertexError::Config(format!("{field} must not be empty.")));
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c == '/' || c == '?' || c == '#' || c == '@')
    {
        return Err(VertexError::Config(format!(
            "{field} contains invalid URL characters."
        )));
    }
    Ok(trimmed)
}

fn missing_relay_address_error() -> VertexError {
    VertexError::Config(format!(
        "{RELAY_KEY_ENV} is set, but the address of the relay is missing; pass --server <address> or set EVA_VERTEX_BASE_URL."
    ))
}

fn validate_base_url(raw: &str, is_google_token: bool) -> Result<String, VertexError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(if is_google_token {
            VertexError::Config("base_url must not be empty.".to_string())
        } else {
            missing_relay_address_error()
        });
    }

    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| VertexError::Config("base_url must include http:// or https://.".into()))?;
    let scheme_lower = scheme.to_ascii_lowercase();

    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() {
        return Err(VertexError::Config("base_url must include a host.".into()));
    }
    if authority.contains('@') {
        return Err(VertexError::Config(
            "base_url must not contain embedded credentials.".into(),
        ));
    }

    let host = extract_host(authority);
    if host.is_empty() {
        return Err(VertexError::Config("base_url must include a host.".into()));
    }

    match scheme_lower.as_str() {
        "https" => Ok(trimmed.to_string()),
        "http" if is_google_token && is_loopback_host(host) => Ok(trimmed.to_string()),
        "http" if !is_google_token && is_plain_authority(authority) && eva_harness::is_nearby(trimmed) => {
            Ok(trimmed.to_string())
        }
        "http" if is_google_token => Err(VertexError::Config(format!(
            "Vertex AI endpoint must use https:// (with a Google sign-in, plain http:// is allowed only on this computer; for a relay in your own network, set {RELAY_KEY_ENV})."
        ))),
        "http" => Err(VertexError::Config(
            "The relay for Vertex AI must use https:// (plain http:// is allowed only on this computer and in your own network)."
                .into(),
        )),
        _ => Err(VertexError::Config(format!(
            "Unsupported URL scheme `{scheme}`; expected https://."
        ))),
    }
}

fn extract_host(authority: &str) -> &str {
    if let Some(rest) = authority.strip_prefix('[') {
        // IPv6 literal: [::1]:8080 -> [::1]
        if let Some(end) = rest.find(']') {
            return &authority[..=end + 1];
        }
        return authority;
    }
    authority.split(':').next().unwrap_or("")
}

/// Whether a host is written so that `is_nearby` and the HTTP library read it alike, with an optional
/// port. The library takes `3221226010` and `0xc000020a` for the public address 192.0.2.10, and signs
/// such as U+3002 for a dot, while `is_nearby` sees a name without a dot, which would be nearby.
fn is_plain_authority(authority: &str) -> bool {
    let end = match authority.starts_with('[') {
        true => authority.find(']').map_or(authority.len(), |at| at + 1),
        false => authority.find(':').unwrap_or(authority.len()),
    };
    let (host, port) = authority.split_at(end);
    let port_is_plain = match port.strip_prefix(':') {
        Some(digits) => !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()),
        None => port.is_empty(),
    };
    let host_is_plain = match host.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        Some(address) => address.parse::<Ipv6Addr>().is_ok(),
        None => is_plain_name(host),
    };
    port_is_plain && host_is_plain
}

/// A name of plain signs. Without a dot it needs a letter and must not be a hexadecimal number.
fn is_plain_name(host: &str) -> bool {
    let low = host.to_ascii_lowercase();
    let is_hex = low.strip_prefix("0x").is_some_and(|rest| rest.bytes().all(|b| b.is_ascii_hexdigit()));
    low.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && (low.contains('.') || low.bytes().any(|b| b.is_ascii_alphabetic()) && !is_hex)
}

fn is_loopback_host(host: &str) -> bool {
    let low = host.to_ascii_lowercase();
    low == "127.0.0.1" || low == "localhost" || low == "[::1]"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_global_and_regional_urls() {
        let global = VertexConfig::new("demo-project", "demo-gemini")
            .build_endpoint_url()
            .unwrap();
        assert_eq!(
            global,
            "https://aiplatform.googleapis.com/v1/projects/demo-project/locations/global/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse"
        );

        let regional = VertexConfig::new("demo-project", "demo-gemini-fast")
            .with_location("europe-west4")
            .build_endpoint_url()
            .unwrap();
        assert_eq!(
            regional,
            "https://europe-west4-aiplatform.googleapis.com/v1/projects/demo-project/locations/europe-west4/publishers/google/models/demo-gemini-fast:streamGenerateContent?alt=sse"
        );
    }

    #[test]
    fn without_a_limit_of_the_person_a_listed_model_may_write_all_it_can() {
        let config = |model: &str| VertexConfig::new("demo-project", model);
        for model in ["gemini-4-neon", "google/gemini-2.5-flash", "gemini-helium@default"] {
            assert_eq!(config(model).max_output_tokens(), 65_536, "{model}");
        }
        // Eva does not know what this one can write.
        assert_eq!(config("gemini-9-new").max_output_tokens(), 4096 + 8192);
        let limited = config("gemini-4-neon").with_answer_budget_tokens(1000).with_thinking_room_tokens(500);
        assert_eq!(limited.max_output_tokens(), 1500);
    }

    #[test]
    fn the_second_try_never_asks_for_more_than_the_model_can_write() {
        let second = |model: &str, answer: u32, room: u32| {
            let config = VertexConfig::new("demo-project", model).with_answer_budget_tokens(answer).with_thinking_room_tokens(room);
            config.with_less_thinking().max_output_tokens()
        };
        assert_eq!(second("gemini-4-neon", 4096, 8192), 4096 + 2 * 8192);
        assert_eq!(second("gemini-4-neon", 4096, 40_000), 65_536);
        assert_eq!(second("gemini-9-new", 4096, 40_000), 84_096);
        assert_eq!(VertexConfig::new("demo-project", "gemini-4-neon").with_less_thinking().max_output_tokens(), 65_536);
    }

    #[test]
    fn missing_project_and_model_are_one_sentence_errors() {
        let err_proj = VertexConfig::new("", "demo-gemini")
            .build_endpoint_url()
            .unwrap_err()
            .to_string();
        assert!(err_proj.contains("--project"));
        assert!(err_proj.contains("settings.toml"));
        assert!(err_proj.ends_with('.'));
        assert!(!err_proj.contains(". "));

        let err_model = VertexConfig::new("demo-project", "")
            .build_endpoint_url()
            .unwrap_err()
            .to_string();
        assert!(err_model.contains("--model"));
        assert!(err_model.contains("settings.toml"));
        assert!(err_model.ends_with('.'));
        assert!(!err_model.contains(". "));
    }

    #[test]
    fn default_thinking_level_and_room_tokens() {
        let cfg = VertexConfig::new("demo-project", "demo-gemini");
        assert_eq!(cfg.thinking_level, ThinkingLevel::Default);
        assert_eq!(cfg.thinking_level.as_api_str(), None);
        assert_eq!(cfg.thinking_room_tokens, 8192);
        assert_eq!(cfg.max_output_tokens(), 4096 + 8192);

        assert_eq!(ThinkingLevel::parse("xhigh").unwrap(), ThinkingLevel::XHigh);
        assert_eq!(ThinkingLevel::XHigh.as_api_str(), Some("xhigh"));
        assert_eq!(ThinkingLevel::parse("max").unwrap(), ThinkingLevel::Max);
        assert_eq!(ThinkingLevel::Max.as_api_str(), Some("max"));
        assert!(ThinkingLevel::parse("ultra").is_err());
    }

    #[test]
    fn rejects_non_https_remote_base_url() {
        let err = VertexConfig::new("demo-project", "demo-gemini")
            .with_base_url("http://example.com")
            .build_endpoint_url()
            .unwrap_err();
        assert!(err.to_string().contains("https://"));
    }

    #[test]
    fn allows_http_loopback_base_url() {
        for base in [
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "http://[::1]:8080",
        ] {
            let url = VertexConfig::new("demo-project", "demo-gemini")
                .with_base_url(base)
                .build_endpoint_url()
                .unwrap();
            assert!(url.starts_with(base));
        }
    }

    #[test]
    fn build_endpoint_url_stays_strict_for_non_loopback_http_and_names_relay_key_env() {
        for base in ["http://192.168.1.20:8080", "http://gpu-box:8080", "http://box.local:8080"] {
            let err = VertexConfig::new("demo-project", "demo-gemini")
                .with_base_url(base)
                .build_endpoint_url()
                .unwrap_err()
                .to_string();
            assert!(err.contains("https://"), "{base}: {err}");
            assert!(err.contains(RELAY_KEY_ENV), "{base}: {err}");
        }
    }

    #[test]
    fn api_key_endpoint_urls_and_address_rules() {
        let no_project = VertexConfig::new("", "demo-gemini")
            .build_endpoint_url_for(SignInKind::ApiKey)
            .unwrap();
        assert_eq!(
            no_project,
            "https://aiplatform.googleapis.com/v1/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse"
        );

        let global_project = VertexConfig::new("demo-project", "demo-gemini")
            .with_location("global")
            .build_endpoint_url_for(SignInKind::ApiKey)
            .unwrap();
        assert_eq!(
            global_project,
            "https://aiplatform.googleapis.com/v1/projects/demo-project/locations/global/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse"
        );

        let regional = VertexConfig::new("demo-project", "demo-gemini")
            .with_location("europe-west4")
            .build_endpoint_url_for(SignInKind::ApiKey)
            .unwrap();
        assert_eq!(
            regional,
            "https://europe-west4-aiplatform.googleapis.com/v1/projects/demo-project/locations/europe-west4/publishers/google/models/demo-gemini:streamGenerateContent?alt=sse"
        );

        let err = VertexConfig::new("", "demo-gemini")
            .with_location("europe-west4")
            .build_endpoint_url_for(SignInKind::ApiKey)
            .unwrap_err();
        assert!(matches!(err, VertexError::Config(_)), "got {err:?}");
        assert!(err.to_string().contains("project"), "{err}");

        for base in [
            "https://aiplatform.googleapis.com",
            "https://europe-west4-aiplatform.googleapis.com",
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "http://[::1]:8080",
        ] {
            let url = VertexConfig::new("", "demo-gemini")
                .with_base_url(base)
                .build_endpoint_url_for(SignInKind::ApiKey)
                .unwrap_or_else(|e| panic!("expected {base} to be allowed: {e}"));
            assert!(url.starts_with(base), "{base} -> {url}");
        }

        for base in [
            "http://aiplatform.googleapis.com",
            "https://example.com",
            "https://aiplatform.googleapis.com.example.com",
            "https://example.com/aiplatform.googleapis.com",
            "https://user@aiplatform.googleapis.com",
            r"https://example.com\-aiplatform.googleapis.com",
            "https://x.example-aiplatform.googleapis.com",
            "http://192.0.2.10",
            "http://gpu-box:8080",
        ] {
            let err = VertexConfig::new("", "demo-gemini")
                .with_base_url(base)
                .build_endpoint_url_for(SignInKind::ApiKey)
                .unwrap_err();
            assert!(matches!(err, VertexError::Config(_)), "expected {base} to be refused: {err:?}");
        }
    }

    #[test]
    fn vertex_silence_defaults_to_600s_and_preserves_user_timeout_overrides() {
        assert_eq!(DEFAULT_TIMEOUT_SECS, 600);
        let default_wait = Duration::from_secs(600);
        for model in [
            "gemini-4-neon",
            "gemini-4-carbon",
            "gemini-4-hydrogen",
            "gemini-3-flash-preview",
            "gemini-2.5-pro",
            "demo-gemini",
        ] {
            let cfg = VertexConfig::new("demo-project", model);
            assert_eq!(cfg.timeout, default_wait, "{model}");
            assert_eq!(cfg.silence(), (default_wait, default_wait), "{model}");

            for custom in [Duration::from_secs(45), Duration::from_secs(900)] {
                let custom_cfg = cfg.clone().with_timeout(custom);
                assert_eq!(custom_cfg.silence(), (custom, custom), "{model} ({custom:?})");
            }
        }
    }
}
