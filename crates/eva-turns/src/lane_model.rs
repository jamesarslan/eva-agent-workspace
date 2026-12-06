//! Convert a configured router [`Lane`] into a boxed harness [`Model`].

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use eva_harness::{Model, OpenAiClient, OpenAiConfig};
use eva_model_vertex::{
    GcloudTokenSource, ThinkingLevel, TokenSource, VertexClient, VertexConfig, VertexError,
    DEFAULT_LOCATION, DEFAULT_TIMEOUT_SECS,
};
use eva_router::{Lane, LaneKind, ModelPurpose, DEFAULT_MAX_OUTPUT_TOKENS};

/// Options controlling how a [`Lane`] is turned into a harness [`Model`].
#[derive(Clone)]
pub struct LaneModelOptions {
    /// Token source for Vertex AI lanes (defaults to Google's `gcloud` CLI).
    pub token_source: Arc<dyn TokenSource>,
    /// Optional base URL override for Vertex AI lanes (used for loopback tests).
    pub vertex_base_url: Option<String>,
    /// Fallback answer token budget when a lane does not set `limits.max_output_tokens`.
    pub default_answer_budget: u32,
}

impl fmt::Debug for LaneModelOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LaneModelOptions")
            .field("vertex_base_url", &self.vertex_base_url)
            .field("default_answer_budget", &self.default_answer_budget)
            .finish_non_exhaustive()
    }
}

impl Default for LaneModelOptions {
    fn default() -> Self {
        Self {
            token_source: Arc::new(GcloudTokenSource::new()),
            vertex_base_url: None,
            default_answer_budget: DEFAULT_MAX_OUTPUT_TOKENS,
        }
    }
}

impl LaneModelOptions {
    /// Create default options using the machine's `gcloud` sign-in and default output budget.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inject a custom token source (for example, a fake token source in tests).
    pub fn with_token_source(mut self, token_source: Arc<dyn TokenSource>) -> Self {
        self.token_source = token_source;
        self
    }

    /// Override the Vertex AI base URL (HTTPS only, or HTTP on loopback for tests).
    pub fn with_vertex_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.vertex_base_url = Some(base_url.into());
        self
    }

    /// Set the fallback answer token budget used when a lane leaves `max_output_tokens` unset.
    pub fn with_default_answer_budget(mut self, tokens: u32) -> Self {
        self.default_answer_budget = tokens;
        self
    }
}

/// A harness [`Model`] built from a configured lane together with the resolved model ID.
pub struct BuiltLaneModel {
    pub model: Box<dyn Model>,
    pub model_id: String,
}

/// Errors produced when converting a [`Lane`] into a harness [`Model`].
#[derive(Debug)]
pub enum LaneModelError {
    /// Command-line lanes cannot run harness tool loops and must be skipped.
    UnsupportedCli { lane_id: String, label: String },
    /// The lane's configuration is missing required fields or has invalid settings.
    InvalidConfig { lane_id: String, message: String },
    /// Building the Vertex AI client failed (e.g. invalid project, model, or thinking level).
    Vertex(VertexError),
}

impl fmt::Display for LaneModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LaneModelError::UnsupportedCli { label, .. } => write!(
                f,
                "{label} is a command-line tool and cannot run harness tools."
            ),
            LaneModelError::InvalidConfig { lane_id, message } => {
                write!(f, "lane '{lane_id}' has invalid configuration: {message}")
            }
            LaneModelError::Vertex(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for LaneModelError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            LaneModelError::Vertex(err) => Some(err),
            _ => None,
        }
    }
}

/// Turn a Vertex or OpenAI-style [`Lane`] into a boxed harness [`Model`], carrying the lane's
/// timeout, answer budget, and (for Vertex) thinking room and thinking level.
///
/// Command-line lanes return [`LaneModelError::UnsupportedCli`] because they cannot run tools
/// through the harness.
pub fn lane_to_model(
    lane: &Lane,
    purpose: ModelPurpose,
    opts: &LaneModelOptions,
) -> Result<BuiltLaneModel, LaneModelError> {
    match &lane.kind {
        LaneKind::Vertex {
            project_id,
            location,
            model,
            fast_model,
        } => {
            let selected_model = match purpose {
                ModelPurpose::FastTool | ModelPurpose::Compaction => {
                    let fast = fast_model.trim();
                    if fast.is_empty() {
                        model.trim()
                    } else {
                        fast
                    }
                }
                ModelPurpose::Reasoning => model.trim(),
            };
            let loc = {
                let trimmed = location.trim();
                if trimmed.is_empty() {
                    DEFAULT_LOCATION
                } else {
                    trimmed
                }
            };
            let thinking_level = ThinkingLevel::parse(&lane.limits.thinking_level)
                .map_err(LaneModelError::Vertex)?;
            let answer_budget = lane.effective_max_tokens(opts.default_answer_budget);
            let timeout = if lane.limits.timeout_secs > 0 {
                Duration::from_secs(lane.limits.timeout_secs)
            } else {
                Duration::from_secs(DEFAULT_TIMEOUT_SECS)
            };

            let mut cfg = VertexConfig::new(project_id.trim(), selected_model)
                .with_location(loc)
                .with_thinking_level(thinking_level)
                .with_answer_budget_tokens(answer_budget)
                .with_thinking_room_tokens(lane.limits.thinking_headroom_tokens)
                .with_timeout(timeout);
            if let Some(ref base_url) = opts.vertex_base_url {
                cfg = cfg.with_base_url(base_url.clone());
            }

            let client = VertexClient::new(cfg, Arc::clone(&opts.token_source))
                .map_err(LaneModelError::Vertex)?;
            Ok(BuiltLaneModel {
                model: Box::new(client),
                model_id: selected_model.to_string(),
            })
        }
        LaneKind::OpenAi {
            base_url,
            model,
            api_key,
        } => {
            let base = base_url.trim();
            if base.is_empty() {
                return Err(LaneModelError::InvalidConfig {
                    lane_id: lane.id.clone(),
                    message: "base_url must not be empty.".to_string(),
                });
            }
            let model_name = model.trim();
            if model_name.is_empty() {
                return Err(LaneModelError::InvalidConfig {
                    lane_id: lane.id.clone(),
                    message: "model must not be empty.".to_string(),
                });
            }

            let mut cfg = OpenAiConfig::new(base, model_name);
            let key = api_key.trim();
            if !key.is_empty() {
                cfg = cfg.with_api_key(key);
            }
            if lane.limits.timeout_secs > 0 {
                cfg = cfg.with_timeout(Duration::from_secs(lane.limits.timeout_secs));
            }
            // Local servers count thinking against `max_tokens`, as Vertex does: the answer
            // budget plus the lane's room to think.
            let max_tokens = lane
                .effective_max_tokens(opts.default_answer_budget)
                .saturating_add(lane.limits.thinking_headroom_tokens);
            if max_tokens > 0 {
                cfg = cfg.with_max_tokens(max_tokens);
            }

            Ok(BuiltLaneModel {
                model: Box::new(OpenAiClient::new(cfg)),
                model_id: model_name.to_string(),
            })
        }
        LaneKind::Cli { .. } => Err(LaneModelError::UnsupportedCli {
            lane_id: lane.id.clone(),
            label: lane.display_label(&lane.id).to_string(),
        }),
    }
}
