//! Configuration and endpoint URL validation for Vertex AI Gemini models.

use std::time::Duration;

use crate::error::VertexError;

/// Default Vertex AI location (`global` uses `https://aiplatform.googleapis.com`).
pub const DEFAULT_LOCATION: &str = "global";

/// Default token budget reserved for the model's visible answer.
pub const DEFAULT_ANSWER_BUDGET_TOKENS: u32 = 4096;

/// Default extra output room for the model's thinking (Vertex counts thinking against
/// `maxOutputTokens`).
pub const DEFAULT_THINKING_ROOM_TOKENS: u32 = 8192;

/// Default HTTP request timeout in seconds.
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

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
    /// Thinking effort (`Default`, `Low`, `Medium`, or `High`).
    pub thinking_level: ThinkingLevel,
    /// Token budget for the visible answer.
    pub answer_budget_tokens: u32,
    /// Extra output tokens added to `answer_budget_tokens` for model thinking.
    pub thinking_room_tokens: u32,
    /// Optional sampling temperature.
    pub temperature: Option<f32>,
    /// HTTP request/stream timeout.
    pub timeout: Duration,
    /// Optional base URL override (HTTPS only, except loopback for tests).
    pub base_url: Option<String>,
}

impl Default for VertexConfig {
    fn default() -> Self {
        Self {
            project: String::new(),
            location: DEFAULT_LOCATION.to_string(),
            model: String::new(),
            thinking_level: ThinkingLevel::default(),
            answer_budget_tokens: DEFAULT_ANSWER_BUDGET_TOKENS,
            thinking_room_tokens: DEFAULT_THINKING_ROOM_TOKENS,
            temperature: None,
            timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            base_url: None,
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
        self.answer_budget_tokens = tokens;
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

    /// Override the Vertex AI base URL (must be HTTPS, or HTTP on loopback for tests).
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    /// Total `maxOutputTokens` sent to Vertex AI (`answer_budget_tokens + thinking_room_tokens`).
    pub fn max_output_tokens(&self) -> u32 {
        self.answer_budget_tokens
            .saturating_add(self.thinking_room_tokens)
    }

    /// Build and validate the `:streamGenerateContent?alt=sse` endpoint URL.
    pub fn build_endpoint_url(&self) -> Result<String, VertexError> {
        let project = validate_project(&self.project)?;
        let location = validate_segment("location", &self.location)?;
        let model = validate_model(&self.model)?;

        let host = match &self.base_url {
            Some(override_url) => validate_base_url(override_url)?,
            None => {
                if location == "global" {
                    "https://aiplatform.googleapis.com".to_string()
                } else {
                    format!("https://{location}-aiplatform.googleapis.com")
                }
            }
        };

        Ok(format!(
            "{host}/v1/projects/{project}/locations/{location}/publishers/google/models/{model}:streamGenerateContent?alt=sse"
        ))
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

fn validate_base_url(raw: &str) -> Result<String, VertexError> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(VertexError::Config("base_url must not be empty.".to_string()));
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
        "http" if is_loopback_host(host) => Ok(trimmed.to_string()),
        "http" => Err(VertexError::Config(
            "Vertex AI endpoint must use https:// (plain http:// is allowed only for loopback tests)."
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
}
