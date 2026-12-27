//! Thin daemon adapter over [`eva_router`].
//!
//! Translates [`EvaConfig`] (`[[lanes]]` or legacy `[models.tier...]`) into [`eva_router::Lane`]s
//! and keeps legacy function signatures working for existing callers and tests.

pub use eva_router::{
    no_progress, EndpointHealth, Lane, LaneKind, ModelPurpose, Progress, RouteRequest, Router,
    RouterReply, DEFAULT_MAX_OUTPUT_TOKENS, OFFLINE_PROGRESS_TEXT,
};
#[cfg(test)]
pub use eva_router::offline_reply_text;

use std::collections::BTreeMap;
use crate::config::{lanes_from_models, vertex_lane_label, EvaConfig, ModelsConfig, VertexAdcConfig};
#[cfg(test)]
use crate::config::ModelEndpointConfig;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eva_router::{HttpClient, HttpError, StdCommandRunner, SystemClock, UreqHttpClient};
use serde_json::{json, Value};

/// Plain sentence returned when a model turn produces no visible answer text.
pub const EMPTY_ANSWER_FALLBACK_TEXT: &str =
    "Eva got no answer from the model this time. Ask again, or see the note below.";

/// Plain-words notice attached when the turn waited and retried while the model server was loading.
pub const MODEL_LOADING_NOTICE_TEXT: &str = "the model was still loading";

const PLAIN_TEXT_RETRY_INSTRUCTION: &str =
    "Answer the user's request now in plain text without thinking aloud.";

/// Plain-language cause of an empty model reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyAnswerCause {
    ThinkingLengthLimit,
    ThinkingOnly,
    EmptyStream,
    ToolOnlyLastStep,
    TimeoutOrEmpty,
}

impl EmptyAnswerCause {
    pub fn notice_text(self) -> &'static str {
        match self {
            Self::ThinkingLengthLimit => "the model used its whole answer length on thinking",
            Self::ThinkingOnly => "the model returned only thinking text and no answer",
            Self::EmptyStream => "the model stream ended before sending an answer",
            Self::ToolOnlyLastStep => "the model finished running tools without writing a final answer",
            Self::TimeoutOrEmpty => "the model did not return an answer in time",
        }
    }

    pub fn log_code(self) -> &'static str {
        match self {
            Self::ThinkingLengthLimit => "thinking_length_limit",
            Self::ThinkingOnly => "thinking_only",
            Self::EmptyStream => "empty_stream",
            Self::ToolOnlyLastStep => "tool_only_last_step",
            Self::TimeoutOrEmpty => "empty_response",
        }
    }
}

impl From<eva_harness::EmptyAnswerReason> for EmptyAnswerCause {
    fn from(reason: eva_harness::EmptyAnswerReason) -> Self {
        match reason {
            eva_harness::EmptyAnswerReason::ThinkingLengthLimit => Self::ThinkingLengthLimit,
            eva_harness::EmptyAnswerReason::ThinkingOnly => Self::ThinkingOnly,
            eva_harness::EmptyAnswerReason::EmptyStream => Self::EmptyStream,
            eva_harness::EmptyAnswerReason::ToolOnlyLastStep => Self::ToolOnlyLastStep,
        }
    }
}

/// Token counts reported by the model server, when available.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenCounts {
    pub prompt_tokens: Option<u64>,
    pub completion_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
}

impl TokenCounts {
    pub fn from_harness_usage(u: &eva_harness::Usage) -> Self {
        Self {
            prompt_tokens: Some(u.prompt_tokens),
            completion_tokens: Some(u.completion_tokens),
            total_tokens: Some(u.total_tokens),
        }
    }

    pub fn from_openai_json(val: &Value) -> Option<Self> {
        let usage = val.get("usage")?;
        let prompt_tokens = usage.get("prompt_tokens").and_then(Value::as_u64);
        let completion_tokens = usage.get("completion_tokens").and_then(Value::as_u64);
        let total_tokens = usage.get("total_tokens").and_then(Value::as_u64);
        if prompt_tokens.is_none() && completion_tokens.is_none() && total_tokens.is_none() {
            None
        } else {
            Some(Self {
                prompt_tokens,
                completion_tokens,
                total_tokens,
            })
        }
    }
}

/// Format the single daemon log line for an empty-answer turn (never includes message text or secrets).
pub fn format_empty_answer_log(
    agent: &str,
    lane: &str,
    cause: EmptyAnswerCause,
    duration_ms: u64,
    tokens: Option<TokenCounts>,
) -> String {
    let mut line = format!(
        "empty_answer agent={} lane={} cause={} duration_ms={}",
        sanitize_log_token(agent),
        sanitize_log_token(lane),
        cause.log_code(),
        duration_ms,
    );
    if let Some(t) = tokens {
        if let Some(p) = t.prompt_tokens {
            line.push_str(&format!(" prompt_tokens={p}"));
        }
        if let Some(c) = t.completion_tokens {
            line.push_str(&format!(" completion_tokens={c}"));
        }
        if let Some(tot) = t.total_tokens {
            line.push_str(&format!(" total_tokens={tot}"));
        }
    }
    line
}

fn sanitize_log_token(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        return "unknown".to_string();
    }
    t.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
static TEST_EMPTY_ANSWER_LOGS: Mutex<Option<Vec<String>>> = Mutex::new(None);

#[cfg(test)]
pub fn with_captured_empty_answer_logs<F, R>(f: F) -> (R, Vec<String>)
where
    F: FnOnce() -> R,
{
    static GUARD: Mutex<()> = Mutex::new(());
    let _lock = GUARD.lock().unwrap_or_else(|e| e.into_inner());
    {
        let mut slot = TEST_EMPTY_ANSWER_LOGS.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(Vec::new());
    }
    let out = f();
    let logs = TEST_EMPTY_ANSWER_LOGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    (out, logs)
}

/// Write one daemon log line for an empty-answer turn (never includes message text or secrets).
pub fn log_empty_answer(
    agent: &str,
    lane: &str,
    cause: EmptyAnswerCause,
    duration_ms: u64,
    tokens: Option<TokenCounts>,
) {
    let line = format_empty_answer_log(agent, lane, cause, duration_ms, tokens);
    eprintln!("{line}");
    #[cfg(test)]
    if let Ok(mut slot) = TEST_EMPTY_ANSWER_LOGS.lock() {
        if let Some(buf) = slot.as_mut() {
            buf.push(line);
        }
    }
}

/// Dot-specific routing policy: triage/watcher dots use fast models; others use reasoning models.
pub fn purpose_for_dot(dot_id: &str) -> ModelPurpose {
    match dot_id {
        "scout" | "sentinel" | "dispatch" => ModelPurpose::FastTool,
        _ => ModelPurpose::Reasoning,
    }
}

/// Display label for a configured model endpoint, falling back to a neutral name when empty.
#[cfg(test)]
pub fn endpoint_label<'a>(ep: &'a ModelEndpointConfig, fallback: &'a str) -> &'a str {
    let t = ep.label.trim();
    if t.is_empty() { fallback } else { t }
}

/// Probe a single legacy [`VertexAdcConfig`].
#[allow(dead_code)]
pub fn probe_vertex_adc(v: &VertexAdcConfig) -> EndpointHealth {
    let lane = Lane {
        id: "tier1_vertex_adc".into(),
        label: vertex_lane_label(v),
        enabled: v.enabled,
        kind: LaneKind::Vertex {
            project_id: v.project_id.clone(),
            location: v.location.clone(),
            model: v.model.clone(),
            fast_model: v.fast_model.clone(),
            api_key: None,
            credentials_file: None,
        },
        purposes: Vec::new(),
        limits: eva_router::LaneLimits {
            timeout_secs: v.timeout_secs,
            max_output_tokens: None,
            thinking_headroom_tokens: v.thinking_headroom_tokens,
            thinking_level: v.thinking_level.clone(),
        },
        read_only: false,
    };
    Router::new(vec![]).probe_lane(&lane)
}

/// Probe the first Vertex lane in `cfg` (from `[[lanes]]` or `[models]`) that uses the Google Cloud
/// sign-in, or return a disabled health entry when there is none.
pub fn probe_vertex_for_config(cfg: &EvaConfig) -> EndpointHealth {
    if let Some(lane) = cfg.google_sign_in_lane() {
        Router::new(vec![]).probe_lane(&lane)
    } else {
        EndpointHealth {
            tier: "vertex".into(),
            label: "Google Vertex ADC".into(),
            base_url: String::new(),
            model: String::new(),
            enabled: false,
            reachable: false,
            needs_reauth: false,
            detail: "disabled".into(),
            next_step: String::new(),
            available_models: Vec::new(),
        }
    }
}

/// Probe all lanes in an ordered lane list.
#[allow(dead_code)]
pub fn probe_lanes(lanes: &[Lane]) -> Vec<EndpointHealth> {
    Router::new(lanes.to_vec()).probe_all()
}

/// Probe all effective lanes for `cfg`.
pub fn probe_all_for_config(cfg: &EvaConfig) -> Vec<EndpointHealth> {
    let router = Router::new(cfg.effective_lanes()).with_not_ready(cfg.lane_not_ready_reasons());
    router.probe_all().into_iter().map(|model| with_key_step(cfg, model)).collect()
}

/// Probe one lane of `cfg`.
pub fn probe_one_for_config(cfg: &EvaConfig, lane: &Lane) -> EndpointHealth {
    let router = Router::new(Vec::new()).with_not_ready(cfg.lane_not_ready_reasons());
    with_key_step(cfg, router.probe_lane(lane))
}

/// Say exactly where a missing key belongs.
fn with_key_step(cfg: &EvaConfig, mut model: EndpointHealth) -> EndpointHealth {
    if let Some(step) = cfg.lane_key_step(&model.tier).filter(|_| model.enabled) {
        model.next_step = step;
    }
    model
}

/// Probe all legacy `[models.tier...]` endpoints.
#[allow(dead_code)]
pub fn probe_all_models(models: &ModelsConfig) -> Vec<EndpointHealth> {
    Router::new(lanes_from_models(models)).probe_all()
}

/// Route a chat request across an ordered list of [`Lane`]s.
#[allow(clippy::too_many_arguments)]
pub fn chat_with_lanes(
    lanes: &[Lane],
    dot_name: &str,
    purpose: ModelPurpose,
    system_prompt: &str,
    history: &[(String, String)],
    user_msg: &str,
    progress: Progress<'_>,
    max_tokens: u32,
) -> RouterReply {
    Router::new(crate::server_effort::decided(lanes)).with_sign_ins(eva_turns::ask_sign_in).chat(
        RouteRequest {
            dot_name,
            purpose,
            system_prompt,
            history,
            user_msg,
            max_tokens,
        },
        progress,
    )
}
/// Details about a reachable lane that returned an empty answer on the classic path.
#[derive(Debug, Clone)]
pub struct EmptyAttempt {
    pub lane_id: String,
    pub model_used: String,
    pub cause: EmptyAnswerCause,
    pub tokens: Option<TokenCounts>,
}

/// Classic router reply together with loading-wait and empty-answer observations.
#[derive(Debug, Clone)]
pub struct DetailedRouterReply {
    pub reply: RouterReply,
    pub waited_for_loading: bool,
    pub empty_attempt: Option<EmptyAttempt>,
    /// What Google said about the API key of a lane, by lane `id`.
    pub key_problems: BTreeMap<String, &'static str>,
    /// Plain failure reasons observed from Codex CLI or sign-in lanes, by lane `id`.
    pub lane_problems: BTreeMap<String, String>,
}

#[derive(Default)]
struct ObservedClassicState {
    waited_for_loading: bool,
    last_empty_attempt: Option<EmptyAttempt>,
    /// By key, because a request does not name its lane.
    key_problems: Vec<(eva_router::ApiKey, &'static str)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HealthStatus {
    Ready,
    Loading,
    Unreachable,
}

struct ObservingHttpClient<'a, H: HttpClient> {
    inner: H,
    lanes: &'a [Lane],
    /// When the turn ends, whichever lane is being tried.
    until: Option<Instant>,
    state: Mutex<ObservedClassicState>,
}

impl<'a, H: HttpClient> ObservingHttpClient<'a, H> {
    fn new(inner: H, lanes: &'a [Lane], until: Option<Instant>) -> Self {
        Self {
            inner,
            lanes,
            until,
            state: Mutex::new(ObservedClassicState::default()),
        }
    }

    /// A lane's own time limit, cut to what is left of the turn.
    fn within_turn(&self, limit: Duration) -> Duration {
        self.until.map_or(limit, |until| limit.min(until.saturating_duration_since(Instant::now())))
    }

    fn lane_for_url(&self, url: &str) -> Option<(String, String)> {
        for lane in self.lanes {
            if let LaneKind::OpenAi { base_url, model, .. } = &lane.kind {
                let expected = format!("{}/chat/completions", base_url.trim_end_matches('/'));
                if expected == url {
                    return Some((lane.id.clone(), model.clone()));
                }
            }
        }
        None
    }

    fn probe_health(&self, url: &str, headers: &[(&str, &str)], timeout: Duration) -> HealthStatus {
        let health_url = build_health_url(url);
        let agent = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(timeout.max(Duration::from_millis(50)))
            .build();
        let mut req = agent.get(&health_url);
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("authorization") {
                req = req.set(k, v);
            }
        }
        match req.call() {
            Ok(resp) => {
                if (200..300).contains(&resp.status()) {
                    HealthStatus::Ready
                } else {
                    HealthStatus::Unreachable
                }
            }
            Err(ureq::Error::Status(503, resp)) => {
                let body = resp.into_string().unwrap_or_default().to_ascii_lowercase();
                if body.contains("loading") || body.is_empty() {
                    HealthStatus::Loading
                } else {
                    HealthStatus::Unreachable
                }
            }
            Err(_) => HealthStatus::Unreachable,
        }
    }

    fn wait_while_loading(&self, url: &str, headers: &[(&str, &str)], budget: Duration) -> Option<Duration> {
        let deadline = Instant::now() + budget;
        let poll_step = (budget / 20).clamp(Duration::from_millis(20), Duration::from_millis(500));
        let mut saw_alive = false;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return if saw_alive { Some(Duration::ZERO) } else { None };
            }
            match self.probe_health(url, headers, remaining) {
                HealthStatus::Ready => {
                    return Some(deadline.saturating_duration_since(Instant::now()));
                }
                HealthStatus::Loading => {
                    saw_alive = true;
                    let sleep_for = poll_step.min(deadline.saturating_duration_since(Instant::now()));
                    if sleep_for.is_zero() {
                        return Some(Duration::ZERO);
                    }
                    std::thread::sleep(sleep_for);
                }
                HealthStatus::Unreachable => {
                    return if saw_alive {
                        Some(deadline.saturating_duration_since(Instant::now()))
                    } else {
                        None
                    };
                }
            }
        }
    }
}

impl<H: HttpClient> HttpClient for &ObservingHttpClient<'_, H> {
    fn get_json(&self, url: &str, headers: &[(&str, &str)], timeout: Duration) -> Result<Value, HttpError> {
        self.inner.get_json(url, headers, timeout)
    }

    fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &Value, timeout: Duration) -> Result<Value, HttpError> {
        let mut req_body = body.clone();
        let is_second_try = req_body
            .get("chat_template_kwargs")
            .and_then(|v| v.get("enable_thinking"))
            .and_then(Value::as_bool)
            == Some(false);
        if is_second_try {
            if let Some(msgs) = req_body.get_mut("messages").and_then(Value::as_array_mut) {
                msgs.push(json!({
                    "role": "user",
                    "content": PLAIN_TEXT_RETRY_INSTRUCTION
                }));
            }
        }

        let timeout = self.within_turn(timeout);
        if timeout.is_zero() {
            return Err(HttpError::Transport("timed out: no time is left for this answer".into()));
        }
        let started = Instant::now();
        let first = self.inner.post_json(url, headers, &req_body, timeout);
        let key = headers.iter().find(|(name, _)| *name == eva_router::GOOGLE_KEY_HEADER);
        if let (Some((_, key)), Err(HttpError::Status(code, said))) = (key, &first) {
            if let Some(problem) = eva_router::google_key_problem(*code, said) {
                self.state.lock().unwrap_or_else(|e| e.into_inner()).key_problems.push((eva_router::ApiKey::new(key), problem));
            }
        }
        let resp = match first {
            Ok(v) => Ok(v),
            Err(err) => {
                let is_loading_503 = matches!(
                    &err,
                    HttpError::Status(503, msg) if msg.to_ascii_lowercase().contains("loading")
                );
                let is_timeout = matches!(
                    &err,
                    HttpError::Transport(msg)
                        if msg.to_ascii_lowercase().contains("timed out")
                            || msg.to_ascii_lowercase().contains("timeout")
                );
                if is_loading_503 || is_timeout {
                    let wait_budget = if is_loading_503 {
                        timeout.saturating_sub(started.elapsed())
                    } else {
                        self.within_turn(timeout)
                    };
                    if !wait_budget.is_zero() {
                        if let Some(remaining) = self.wait_while_loading(url, headers, wait_budget) {
                            let retry_timeout = self.within_turn(if is_loading_503 {
                                remaining
                            } else {
                                remaining.max(timeout)
                            });
                            if !retry_timeout.is_zero() {
                                if let Ok(mut st) = self.state.lock() {
                                    st.waited_for_loading = true;
                                }
                                self.inner.post_json(url, headers, &req_body, retry_timeout)
                            } else {
                                Err(err)
                            }
                        } else {
                            Err(err)
                        }
                    } else {
                        Err(err)
                    }
                } else {
                    Err(err)
                }
            }
        };

        if let Ok(val) = &resp {
            if url.ends_with("/chat/completions") {
                let choice = &val["choices"][0];
                let raw_content = choice["message"]["content"].as_str().unwrap_or("");
                let reasoning = choice["message"]["reasoning_content"].as_str().unwrap_or("");
                let finish_reason = choice["finish_reason"].as_str().unwrap_or("");
                let clean = eva_router::strip_thinking(raw_content);
                if clean.trim().is_empty() {
                    let cause = if finish_reason == "length" {
                        EmptyAnswerCause::ThinkingLengthLimit
                    } else if !reasoning.trim().is_empty() || !raw_content.trim().is_empty() {
                        EmptyAnswerCause::ThinkingOnly
                    } else {
                        EmptyAnswerCause::EmptyStream
                    };
                    let (lane_id, fallback_model) = self
                        .lane_for_url(url)
                        .unwrap_or_else(|| ("openai".to_string(), "openai".to_string()));
                    let model_used = val["model"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&fallback_model)
                        .to_string();
                    let tokens = TokenCounts::from_openai_json(val);
                    if let Ok(mut st) = self.state.lock() {
                        // Preserve the initial cause on a second try if it also came back empty,
                        // while updating token counts when the server reported them.
                        let preserved_cause = st
                            .last_empty_attempt
                            .as_ref()
                            .filter(|prev| prev.lane_id == lane_id)
                            .map(|prev| prev.cause)
                            .unwrap_or(cause);
                        let merged_tokens = tokens.or_else(|| {
                            st.last_empty_attempt.as_ref().and_then(|prev| prev.tokens)
                        });
                        st.last_empty_attempt = Some(EmptyAttempt {
                            lane_id,
                            model_used,
                            cause: preserved_cause,
                            tokens: merged_tokens,
                        });
                    }
                }
            }
        }

        resp
    }
}

fn build_health_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    if let Some(scheme_end) = trimmed.find("://") {
        let rest = &trimmed[scheme_end + 3..];
        if let Some(slash) = rest.find('/') {
            return format!("{}/health", &trimmed[..scheme_end + 3 + slash]);
        }
    }
    format!("{trimmed}/health")
}

/// Route a chat request across an ordered list of [`Lane`]s while observing loading retries
/// and empty-answer causes on the classic path. `until` ends all of it, whichever lane is tried.
#[allow(clippy::too_many_arguments)]
pub fn chat_with_lanes_detailed(
    lanes: &[Lane],
    dot_name: &str,
    purpose: ModelPurpose,
    system_prompt: &str,
    history: &[(String, String)],
    user_msg: &str,
    progress: Progress<'_>,
    max_tokens: u32,
    until: Option<Instant>,
) -> DetailedRouterReply {
    let http = ObservingHttpClient::new(UreqHttpClient, lanes, until);
    let mut tried = crate::server_effort::decided(lanes);
    if let Some(until) = until {
        // For a command line, 0 means that it has no limit of its own.
        let left = until.saturating_duration_since(Instant::now()).as_secs().max(1);
        for limit in tried.iter_mut().map(|l| &mut l.limits.timeout_secs) {
            *limit = if *limit == 0 { left } else { left.min(*limit) };
        }
    }
    let cmd = ObservingCommandRunner::new(StdCommandRunner, &tried);
    let observer = SignInObserver::start();
    let reply = Router::with_env(tried.clone(), &http, &cmd, SystemClock).with_sign_ins(ask_sign_in_observed).chat(
        RouteRequest {
            dot_name,
            purpose,
            system_prompt,
            history,
            user_msg,
            max_tokens,
        },
        progress,
    );
    let mut lane_problems = observer.finish();
    lane_problems.extend(cmd.problems.into_inner().unwrap_or_default());
    let st = http.state.into_inner().unwrap_or_default();
    DetailedRouterReply {
        reply,
        waited_for_loading: st.waited_for_loading,
        empty_attempt: st.last_empty_attempt,
        key_problems: key_problems(lanes, &st.key_problems),
        lane_problems,
    }
}

thread_local! {
    static SIGN_IN_PROBLEMS: std::cell::RefCell<Option<BTreeMap<String, String>>> = const { std::cell::RefCell::new(None) };
}

struct SignInObserver;

impl SignInObserver {
    fn start() -> Self {
        SIGN_IN_PROBLEMS.with(|slot| *slot.borrow_mut() = Some(BTreeMap::new()));
        Self
    }
    fn finish(self) -> BTreeMap<String, String> {
        SIGN_IN_PROBLEMS.with(|slot| slot.borrow_mut().take()).unwrap_or_default()
    }
}

impl Drop for SignInObserver {
    fn drop(&mut self) {
        SIGN_IN_PROBLEMS.with(|slot| *slot.borrow_mut() = None);
    }
}

fn ask_sign_in_observed(lane: &Lane, request: &RouteRequest<'_>) -> Result<(String, String), String> {
    eva_turns::ask_sign_in(lane, request).map_err(|err| {
        let text = err.strip_prefix("model error: ").unwrap_or(&err);
        if let Some(reason) = eva_turns::codex::from_text(text) {
            SIGN_IN_PROBLEMS.with(|slot| {
                if let Some(map) = slot.borrow_mut().as_mut() {
                    map.insert(lane.id.clone(), reason.into_message());
                }
            });
        }
        err
    })
}

struct ObservingCommandRunner<'a, C> {
    inner: C,
    lanes: &'a [Lane],
    problems: Mutex<BTreeMap<String, String>>,
}

impl<'a, C> ObservingCommandRunner<'a, C> {
    fn new(inner: C, lanes: &'a [Lane]) -> Self {
        Self { inner, lanes, problems: Mutex::default() }
    }

    fn observe(&self, program: &str, args: &[&str], out: &eva_router::CommandOutput) {
        if out.success {
            return;
        }
        let Some(lane) = matching_cli_lane(self.lanes, program, args) else { return };
        if !is_codex_cli(lane, program, args) {
            return;
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if let Some(reason) = eva_turns::codex::from_output(&out.stdout, &out.stderr, now) {
            self.problems
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(lane.id.clone(), reason.into_message());
        }
    }
}

impl<C: eva_router::CommandRunner> eva_router::CommandRunner for &ObservingCommandRunner<'_, C> {
    fn run(&self, program: &str, args: &[&str], stdin: Option<&str>, timeout: Duration) -> Result<eva_router::CommandOutput, String> {
        let out = self.inner.run(program, args, stdin, timeout)?;
        self.observe(program, args, &out);
        Ok(out)
    }

    fn run_with_optional_timeout(
        &self,
        program: &str,
        args: &[&str],
        stdin: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<eva_router::CommandOutput, String> {
        let out = self.inner.run_with_optional_timeout(program, args, stdin, timeout)?;
        self.observe(program, args, &out);
        Ok(out)
    }
}

fn matching_cli_lane<'a>(lanes: &'a [Lane], program: &str, args: &[&str]) -> Option<&'a Lane> {
    lanes.iter().find(|lane| match &lane.kind {
        LaneKind::Cli { bin, args: lane_args, preset, .. } if bin == program => {
            if !lane_args.is_empty() {
                lane_args.len() == args.len() && lane_args.iter().zip(args).all(|(a, b)| a == b)
            } else if !preset.trim().is_empty() {
                args.ends_with(&["--preset", preset.as_str()])
            } else {
                args.is_empty()
            }
        }
        _ => false,
    })
}

fn is_codex_cli(lane: &Lane, program: &str, args: &[&str]) -> bool {
    let stem = std::path::Path::new(program).file_stem().and_then(|s| s.to_str()).unwrap_or("");
    stem.eq_ignore_ascii_case("codex")
        || matches!(&lane.kind, LaneKind::Cli { probe_bin, .. } if probe_bin.eq_ignore_ascii_case("codex"))
        || (args.contains(&"exec") && args.contains(&"--json"))
}

fn key_problems(lanes: &[Lane], heard: &[(eva_router::ApiKey, &'static str)]) -> BTreeMap<String, &'static str> {
    let of = |lane: &Lane| match &lane.kind {
        LaneKind::Vertex { api_key: Some(key), .. } if key.is_empty() => Some(eva_router::GOOGLE_KEY_MISSING),
        LaneKind::Vertex { api_key: Some(key), .. } => heard.iter().find(|(asked, _)| asked == key).map(|(_, problem)| *problem),
        _ => None,
    };
    lanes.iter().filter_map(|lane| Some((lane.id.clone(), of(lane)?))).collect()
}

/// Route a chat request across `cfg`'s configured lanes, skipping any lane marked not ready.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn chat_with_config_lanes(
    cfg: &EvaConfig,
    dot_name: &str,
    purpose: ModelPurpose,
    system_prompt: &str,
    history: &[(String, String)],
    user_msg: &str,
    progress: Progress<'_>,
    max_tokens: u32,
) -> RouterReply {
    Router::new(cfg.effective_lanes())
        .with_not_ready(cfg.lane_not_ready_reasons())
        .chat(
            RouteRequest {
                dot_name,
                purpose,
                system_prompt,
                history,
                user_msg,
                max_tokens,
            },
            progress,
        )
}

/// Route a chat request using legacy [`ModelsConfig`] (default reasoning purpose, no progress).
#[allow(dead_code)]
pub fn chat_with_hybrid_router(
    models: &ModelsConfig,
    dot_name: &str,
    system_prompt: &str,
    history: &[(String, String)],
    user_msg: &str,
) -> RouterReply {
    chat_with_purpose_router(models, dot_name, ModelPurpose::Reasoning, system_prompt, history, user_msg)
}

/// Route a chat request using legacy [`ModelsConfig`] with an explicit purpose.
pub fn chat_with_purpose_router(
    models: &ModelsConfig,
    dot_name: &str,
    purpose: ModelPurpose,
    system_prompt: &str,
    history: &[(String, String)],
    user_msg: &str,
) -> RouterReply {
    chat_with_purpose_router_progress(models, dot_name, purpose, system_prompt, history, user_msg, &no_progress)
}

/// Same as [`chat_with_purpose_router`], reporting each lane hop / failover to `progress`.
pub fn chat_with_purpose_router_progress(
    models: &ModelsConfig,
    dot_name: &str,
    purpose: ModelPurpose,
    system_prompt: &str,
    history: &[(String, String)],
    user_msg: &str,
    progress: Progress<'_>,
) -> RouterReply {
    chat_with_purpose_router_max_tokens(
        models,
        dot_name,
        purpose,
        system_prompt,
        history,
        user_msg,
        progress,
        DEFAULT_MAX_OUTPUT_TOKENS,
    )
}

/// [`chat_with_purpose_router_progress`] with an explicit output-token budget.
#[allow(clippy::too_many_arguments)]
pub fn chat_with_purpose_router_max_tokens(
    models: &ModelsConfig,
    dot_name: &str,
    purpose: ModelPurpose,
    system_prompt: &str,
    history: &[(String, String)],
    user_msg: &str,
    progress: Progress<'_>,
    max_tokens: u32,
) -> RouterReply {
    let lanes = lanes_from_models(models);
    chat_with_lanes(&lanes, dot_name, purpose, system_prompt, history, user_msg, progress, max_tokens)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_config_str;
    use eva_router::{Clock, CommandOutput, CommandRunner, HttpClient, HttpError};
    use serde_json::{json, Value};
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::time::Duration;

    #[derive(Clone, Debug, PartialEq)]
    enum RecordedCall {
        HttpPost {
            url: String,
            headers: Vec<(String, String)>,
            body: Value,
            timeout_secs: u64,
        },
        CmdRun {
            program: String,
            args: Vec<String>,
            stdin: Option<String>,
            timeout_secs: u64,
        },
    }

    struct RecordingFake {
        calls: RefCell<Vec<RecordedCall>>,
        post_replies: RefCell<VecDeque<Result<Value, HttpError>>>,
        cmd_replies: RefCell<VecDeque<Result<CommandOutput, String>>>,
    }

    impl RecordingFake {
        fn new(
            post_replies: Vec<Result<Value, HttpError>>,
            cmd_replies: Vec<Result<CommandOutput, String>>,
        ) -> Self {
            Self {
                calls: RefCell::new(Vec::new()),
                post_replies: RefCell::new(post_replies.into()),
                cmd_replies: RefCell::new(cmd_replies.into()),
            }
        }
    }

    struct FakeHttpRef<'a>(&'a RecordingFake);
    struct FakeCmdRef<'a>(&'a RecordingFake);
    struct FixedClock;

    impl HttpClient for FakeHttpRef<'_> {
        fn get_json(&self, _url: &str, _headers: &[(&str, &str)], _timeout: Duration) -> Result<Value, HttpError> {
            Err(HttpError::Transport("unused".into()))
        }

        fn post_json(&self, url: &str, headers: &[(&str, &str)], body: &Value, timeout: Duration) -> Result<Value, HttpError> {
            self.0.calls.borrow_mut().push(RecordedCall::HttpPost {
                url: url.to_string(),
                headers: headers.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())).collect(),
                body: body.clone(),
                timeout_secs: timeout.as_secs(),
            });
            self.0
                .post_replies
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err(HttpError::Transport("connection refused".into())))
        }
    }

    impl CommandRunner for FakeCmdRef<'_> {
        fn run(&self, program: &str, args: &[&str], stdin: Option<&str>, timeout: Duration) -> Result<CommandOutput, String> {
            self.0.calls.borrow_mut().push(RecordedCall::CmdRun {
                program: program.to_string(),
                args: args.iter().map(|s| s.to_string()).collect(),
                stdin: stdin.map(str::to_string),
                timeout_secs: timeout.as_secs(),
            });
            self.0
                .cmd_replies
                .borrow_mut()
                .pop_front()
                .unwrap_or_else(|| Err("no reply".into()))
        }
    }

    impl Clock for FixedClock {
        fn now_ms(&self) -> u64 {
            1_700_000_000_000
        }
    }

    #[test]
    fn what_google_said_about_a_key_is_kept_for_the_lane_it_belongs_to() {
        let keyed = |id: &str, key: &str| format!("[[lanes]]\nid = \"{id}\"\nkind = \"vertex\"\nmodel = \"demo\"\n{key}\n");
        let mut cfg = load_config_str(&[
            keyed("refused", "api_key = \"demo-google-key-1\""),
            keyed("missing", "api_key = \"demo-google-key-2\""),
            keyed("cloud", "project_id = \"demo-project\""),
        ].concat()).unwrap();
        cfg.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
        let mut lanes = cfg.file_lanes();
        if let LaneKind::Vertex { api_key, .. } = &mut lanes[1].kind {
            *api_key = Some(eva_router::ApiKey::new(""));
        }
        let fake = RecordingFake::new(vec![Err(HttpError::Status(400, "API key not valid.".into()))], vec![]);
        let http = ObservingHttpClient::new(FakeHttpRef(&fake), &lanes, None);
        let headers = [(eva_router::GOOGLE_KEY_HEADER, "demo-google-key-1")];
        assert!((&http).post_json("https://aiplatform.googleapis.com/v1/demo", &headers, &json!({}), Duration::from_secs(5)).is_err());
        let told = key_problems(&lanes, &http.state.lock().unwrap().key_problems);
        let expected = [("missing", eva_router::GOOGLE_KEY_MISSING), ("refused", eva_router::GOOGLE_KEY_REFUSED)];
        assert_eq!(told.iter().map(|(id, why)| (id.as_str(), *why)).collect::<Vec<_>>(), expected);
    }

    #[test]
    fn a_turn_that_is_nearly_over_cuts_the_time_limit_of_every_lane() {
        let fake = RecordingFake::new(vec![Ok(json!({"choices": [{"message": {"content": "Hi."}}]}))], vec![]);
        let ask = |until| {
            let http = ObservingHttpClient::new(FakeHttpRef(&fake), &[], until);
            (&http).post_json("http://127.0.0.1:1/v1/chat/completions", &[], &json!({}), Duration::from_secs(240))
        };
        let now = Instant::now();
        assert!(ask(Some(now + Duration::from_secs(20))).is_ok());
        assert!(ask(Some(now)).unwrap_err().to_string().contains("timed out"));
        let calls = fake.calls.borrow();
        assert_eq!(calls.len(), 1, "no lane is asked once the time is up");
        assert!(matches!(calls[0], RecordedCall::HttpPost { timeout_secs, .. } if timeout_secs <= 20), "{:?}", calls[0]);
    }

    #[test]
    fn old_models_config_and_new_lanes_config_make_identical_calls_in_order() {
        let old_toml = r#"
[models.tier1_vertex_adc]
enabled = true
project_id = "demo-proj"
location = "global"
model = "gemini-4-neon"
fast_model = "gemini-4-hydrogen"
thinking_headroom_tokens = 6144
thinking_level = "low"
timeout_secs = 60

[models.tier2_windows_gpu]
enabled = true
label = "Local GPU model"
base_url = "http://127.0.0.1:10521/v1"
model = "qwen3.8-lora"
timeout_secs = 45

[models.tier3_codex_wrapper]
enabled = true
omp_bin = "omp"
omp_preset = "codex-sol"
codex_bin = "codex"
timeout_secs = 90

[models.tier4_amazon_ergo]
enabled = true
omp_bin = "omp"
omp_preset = "backup-cli"
codex_bin = ""
timeout_secs = 110

[models.tier4_fedora_local]
enabled = true
label = "Backup model on this computer"
base_url = "http://127.0.0.1:8081/v1"
model = "Qwen3.5-9B"
timeout_secs = 60
"#;

        let new_toml = r#"
[[lanes]]
id = "cloud-vertex"
label = "Google Vertex AI (gemini-4-neon)"
kind = "vertex"
enabled = true
project_id = "demo-proj"
location = "global"
model = "gemini-4-neon"
fast_model = "gemini-4-hydrogen"
thinking_headroom_tokens = 6144
thinking_level = "low"
timeout_secs = 60

[[lanes]]
id = "local-gpu"
label = "Local GPU model"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:10521/v1"
model = "qwen3.8-lora"
timeout_secs = 45

[[lanes]]
id = "cli-primary"
label = "OMP (codex-sol)"
kind = "cli"
enabled = true
bin = "omp"
preset = "codex-sol"
probe_bin = "codex"
timeout_secs = 90

[[lanes]]
id = "cli-backup"
label = "Backup CLI (backup-cli)"
kind = "cli"
enabled = true
bin = "omp"
preset = "backup-cli"
timeout_secs = 110

[[lanes]]
id = "local-backup"
label = "Backup model on this computer"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:8081/v1"
model = "Qwen3.5-9B"
timeout_secs = 60
read_only = true
"#;

        let old_cfg = load_config_str(old_toml).unwrap();
        let new_cfg = load_config_str(new_toml).unwrap();
        assert!(!old_cfg.lanes_override_models);
        assert!(!new_cfg.lanes_override_models);

        let make_fake = || {
            RecordingFake::new(
                vec![
                    // 1. Vertex fast_model fails (500)
                    Err(HttpError::Status(500, "unavailable".into())),
                    // 2. Vertex main model fails (500)
                    Err(HttpError::Status(500, "unavailable".into())),
                    // 3. Local GPU OpenAI server unreachable
                    Err(HttpError::Transport("connection refused".into())),
                    // 4. Local backup OpenAI server answers
                    Ok(json!({"model": "Qwen3.5-9B", "choices": [{"finish_reason": "stop", "message": {"content": "backup answer"}}]})),
                ],
                vec![
                    // Vertex ADC token for fast_model
                    Ok(CommandOutput { success: true, stdout: "tok-demo\n".into(), stderr: String::new() }),
                    // Vertex ADC token for main model retry
                    Ok(CommandOutput { success: true, stdout: "tok-demo\n".into(), stderr: String::new() }),
                    // CLI primary fails
                    Ok(CommandOutput { success: false, stdout: String::new(), stderr: "rate limited".into() }),
                    // CLI backup fails
                    Ok(CommandOutput { success: false, stdout: String::new(), stderr: "rate limited".into() }),
                ],
            )
        };

        let history = vec![("user".to_string(), "earlier".to_string())];
        let run = |lanes: Vec<Lane>| {
            let fake = make_fake();
            let router = Router::with_env(lanes, FakeHttpRef(&fake), FakeCmdRef(&fake), FixedClock);
            let events = RefCell::new(Vec::new());
            let sink = |stage: &str, text: &str, model: Option<&str>| {
                events.borrow_mut().push((stage.to_string(), text.to_string(), model.map(str::to_string)));
            };
            let reply = router.chat(
                RouteRequest {
                    dot_name: "Eva",
                    purpose: ModelPurpose::FastTool,
                    system_prompt: "sys",
                    history: &history,
                    user_msg: "hello",
                    max_tokens: DEFAULT_MAX_OUTPUT_TOKENS,
                },
                &sink,
            );
            (reply, fake.calls.into_inner(), events.into_inner())
        };

        let (old_reply, old_calls, old_events) = run(old_cfg.effective_lanes());
        let (new_reply, new_calls, new_events) = run(new_cfg.effective_lanes());

        assert_eq!(old_calls, new_calls, "old and new configs must make identical calls in order");
        assert_eq!(old_events, new_events, "old and new configs must emit identical progress events");
        assert_eq!(old_reply.tier_used, "tier4_fedora_local");
        assert_eq!(new_reply.tier_used, "local-backup");
        assert_eq!(old_reply.content, new_reply.content);
        assert_eq!(old_reply.model_used, new_reply.model_used);
        assert_eq!(old_reply.lane_label, new_reply.lane_label);
        assert!(old_reply.read_only);
        assert!(new_reply.read_only);
    }

    #[test]
    fn lanes_override_models_when_both_are_present() {
        let both = r#"
[models.tier2_windows_gpu]
enabled = true
label = "Old GPU"
base_url = "http://127.0.0.1:10521/v1"
model = "old-model"

[[lanes]]
id = "custom-local"
label = "Custom local"
kind = "openai"
base_url = "http://127.0.0.1:9000/v1"
model = "new-model"
"#;
        let cfg = load_config_str(both).unwrap();
        assert!(cfg.lanes_override_models);
        let lanes = cfg.effective_lanes();
        assert_eq!(lanes.len(), 1);
        assert_eq!(lanes[0].id, "custom-local");
    }

    #[test]
    fn lanes_only_config_routes_every_caller_only_to_configured_lane() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let hits_bg = Arc::clone(&hits);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        listener.set_nonblocking(true).unwrap();
        let srv = std::thread::spawn(move || {
            while !stop_bg.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        // An accepted connection can start non-blocking like its listener
                        // (macOS, Windows); a read before the request arrives would see nothing.
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        // Read the whole request (head and body) before answering. Closing a
                        // connection that still has unread bytes makes Windows reset it, and the
                        // caller then sees an aborted connection instead of the answer.
                        let mut raw: Vec<u8> = Vec::new();
                        let mut buf = [0u8; 8192];
                        loop {
                            let n = match stream.read(&mut buf) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => n,
                            };
                            raw.extend_from_slice(&buf[..n]);
                            if let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
                                let body_len = head
                                    .lines()
                                    .find_map(|l| l.strip_prefix("content-length:"))
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                                    .unwrap_or(0);
                                if raw.len() >= head_end + 4 + body_len {
                                    break;
                                }
                            }
                        }
                        let req_txt = String::from_utf8_lossy(&raw).to_string();
                        let first_line = req_txt.lines().next().unwrap_or("").to_string();
                        hits_bg.lock().unwrap().push(first_line.clone());
                        let body = if first_line.starts_with("GET ") {
                            json!({ "data": [{ "id": "demo-local" }] }).to_string()
                        } else if req_txt.contains("Evidence Judge") {
                            json!({
                                "model": "demo-local",
                                "choices": [{
                                    "finish_reason": "stop",
                                    "message": {
                                        "content": "{\"verdict\":\"SAFE\",\"evidence_sufficiency_pct\":95,\"send_allowed\":true,\"risk_score\":5,\"hazards\":[],\"summary\":\"All checks verified.\"}"
                                    }
                                }]
                            })
                            .to_string()
                        } else if req_txt.contains("queue_draft_trigger") {
                            json!({
                                "model": "demo-local",
                                "choices": [{
                                    "finish_reason": "stop",
                                    "message": {
                                        "content": "Queued a draft.\n```eva_action\n{\"action\":\"queue_draft\",\"title\":\"Demo Draft\",\"body\":\"Status update\"}\n```"
                                    }
                                }]
                            })
                            .to_string()
                        } else {
                            json!({
                                "model": "demo-local",
                                "choices": [{
                                    "finish_reason": "stop",
                                    "message": { "content": "ok from single lane" }
                                }]
                            })
                            .to_string()
                        };
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let toml_txt = format!(
            r#"
[[lanes]]
id = "only-local"
label = "Only Local"
kind = "openai"
base_url = "http://{addr}/v1"
model = "demo-local"
timeout_secs = 10
"#
        );
        let cfg = load_config_str(&toml_txt).unwrap();
        assert_eq!(cfg.effective_lanes().len(), 1);
        assert_eq!(cfg.effective_lanes()[0].id, "only-local");
        assert!(cfg.first_vertex_lane().is_none());

        // 1. Probes (overview / brief / Telegram /status)
        let probed = probe_all_for_config(&cfg);
        assert_eq!(probed.len(), 1);
        assert_eq!(probed[0].tier, "only-local");
        assert!(probed[0].reachable);
        let vertex = probe_vertex_for_config(&cfg);
        assert!(!vertex.enabled);

        // 2. Evidence check (API, draft queue, Telegram /verify)
        let ev = crate::evidence_gate::run_evidence_gate_lanes(
            &cfg.effective_lanes(),
            &crate::evidence_gate::EvidenceCheckInput {
                title: "Check".into(),
                diff_or_artifact: "+ok".into(),
                execution_log: "ok".into(),
                proposed_message: "ok".into(),
                run_id: None,
            },
        );
        assert_eq!(ev.judge_tier, "only-local");
        assert_eq!(ev.verdict, "SAFE");

        // 3. Classic chat turn with queue_draft action (hits both chat + evidence gate)
        let tmp = std::env::temp_dir().join(format!("eva-lanes-only-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&tmp).unwrap();
        let db = crate::db::EvaDb::open(tmp.join("eva.db")).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let (msg, _) = crate::agent::run_dot_turn_cancellable(
            &cfg,
            &db,
            "eva",
            "",
            "owner",
            "queue_draft_trigger",
            &no_progress,
            &cancel,
        )
        .unwrap();
        assert_eq!(msg.model_used, "demo-local");

        // 4. Compaction (auto-compaction in classic & harness, /api/compact, Telegram /compact)
        for i in 0..4 {
            db.append_message("eva", "user", "owner", &format!("durable fact {i}")).unwrap();
        }
        let comp = crate::memory::compact_dot_history_lanes(&cfg.effective_lanes(), &db, "eva").unwrap();
        assert!(!comp.is_empty());

        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = srv.join();
        let _ = std::fs::remove_dir_all(&tmp);

        let recorded = hits.lock().unwrap();
        // 1 probe GET + 1 direct evidence check + 1 chat turn + 1 draft evidence check + 1 compaction = 5
        assert_eq!(recorded.len(), 5, "expected 5 requests solely to configured lane, got {recorded:?}");
    }

    #[test]
    fn env_and_vault_lanes_send_bearer_keys_skip_not_ready_and_never_leak_secret() {
        use eva_plugins::{MemoryVault, Vault, VAULT_SERVICE};
        use std::io::{ErrorKind, Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        let env_secret = "sk-planted-daemon-env-991122";
        let vault_secret = "sk-planted-daemon-vault-334455";

        // Stand-in OpenAI-compatible HTTP server recording Authorization headers.
        // Reads complete HTTP requests (headers + Content-Length body) before writing
        // and shutting down the write half, avoiding partial reads and TCP RST on macOS
        // under CPU load. Runs until `stop` is signaled and woken cleanly.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://127.0.0.1:{}/v1", addr.port());
        let seen_auth: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen_auth);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let srv = std::thread::spawn(move || {
            loop {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(err)
                        if matches!(
                            err.kind(),
                            ErrorKind::Interrupted
                                | ErrorKind::ConnectionAborted
                                | ErrorKind::WouldBlock
                        ) =>
                    {
                        if stop_bg.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    }
                    Err(err) => panic!("stand-in listener accept failed: {err}"),
                };
                if stop_bg.load(Ordering::Acquire) {
                    break;
                }
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut raw = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut header_end = None;
                let mut content_len = 0usize;
                loop {
                    match stream.read(&mut chunk) {
                        Ok(0) => break,
                        Ok(n) => {
                            raw.extend_from_slice(&chunk[..n]);
                            if header_end.is_none() {
                                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                    let end = pos + 4;
                                    header_end = Some(end);
                                    let hdr_txt = String::from_utf8_lossy(&raw[..end]);
                                    content_len = hdr_txt
                                        .lines()
                                        .find_map(|line| {
                                            let (k, v) = line.split_once(':')?;
                                            if k.trim().eq_ignore_ascii_case("content-length") {
                                                v.trim().parse::<usize>().ok()
                                            } else {
                                                None
                                            }
                                        })
                                        .unwrap_or(0);
                                }
                            }
                            if let Some(end) = header_end {
                                if raw.len() >= end + content_len {
                                    break;
                                }
                            }
                        }
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                if raw.is_empty() {
                    continue;
                }
                let req_txt = String::from_utf8_lossy(&raw).into_owned();
                let auth_line = req_txt
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("authorization:"))
                    .unwrap_or("")
                    .trim()
                    .to_string();
                seen_clone.lock().unwrap().push(auth_line);
                let body = if req_txt.starts_with("GET ") {
                    r#"{"data":[{"id":"demo-model"}]}"#
                } else {
                    r#"{"model":"demo-model","choices":[{"finish_reason":"stop","message":{"content":"ok from standin"}}]}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                let _ = stream.shutdown(Shutdown::Write);
            }
        });
        let toml_txt = format!(
            r#"
[[lanes]]
id = "missing-env"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:1/v1"
model = "demo-model"
api_key_env = "MISSING_KEY_VAR"

[[lanes]]
id = "missing-vault"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:1/v1"
model = "demo-model"
api_key_vault = "lane:missing-vault"

[[lanes]]
id = "both-conflict"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:1/v1"
model = "demo-model"
api_key_env = "ENV_KEY_VAR"
api_key_vault = "lane:vault-ok"

[[lanes]]
id = "env-lane"
kind = "openai"
enabled = true
base_url = "{base_url}"
model = "demo-model"
api_key_env = "ENV_KEY_VAR"

[[lanes]]
id = "vault-lane"
kind = "openai"
enabled = true
base_url = "{base_url}"
model = "demo-model"
api_key_vault = "lane:vault-ok"
"#
        );

        let vault = MemoryVault::new();
        vault.put(VAULT_SERVICE, "lane:vault-ok", vault_secret).unwrap();
        let mut cfg = load_config_str(&toml_txt).unwrap();
        cfg.resolve_lane_keys_with(
            |k| if k == "ENV_KEY_VAR" { Some(env_secret.to_string()) } else { None },
            &vault,
        );

        // 1. Probe reports not-ready reasons without calling network for those 3 lanes; probes the 2 ready lanes with their keys.
        let health = probe_all_for_config(&cfg);
        assert_eq!(health.len(), 5);
        assert!(!health[0].reachable);
        assert_eq!(health[0].detail, "the key variable MISSING_KEY_VAR is not set");
        assert!(!health[1].reachable);
        assert_eq!(health[1].detail, "the vault key 'lane:missing-vault' is not set");
        assert!(!health[2].reachable);
        assert!(health[2].detail.contains("both api_key_env and api_key_vault"));
        assert!(health[3].reachable);
        assert!(health[4].reachable);
        let health_json = serde_json::to_string(&health).unwrap();
        assert!(!health_json.contains(env_secret));
        assert!(!health_json.contains(vault_secret));

        // 2. Chat skips the 3 not-ready lanes and hits env-lane with env_secret.
        let events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let ev_clone = Arc::clone(&events);
        let progress = move |stage: &str, msg: &str, model: Option<&str>| {
            ev_clone.lock().unwrap().push(format!("{stage}:{msg}:{model:?}"));
        };
        let reply1 = chat_with_config_lanes(
            &cfg,
            "Eva",
            ModelPurpose::Reasoning,
            "sys",
            &[],
            "hi",
            &progress,
            64,
        );
        assert_eq!(reply1.tier_used, "env-lane");
        assert_eq!(reply1.content, "ok from standin");
        assert!(!reply1.content.contains(env_secret));

        // 3. Disable env-lane, re-resolve, and chat hits vault-lane with vault_secret.
        cfg.lanes[3].enabled = false;
        cfg.resolve_lane_keys_with(
            |k| if k == "ENV_KEY_VAR" { Some(env_secret.to_string()) } else { None },
            &vault,
        );
        let reply2 = chat_with_config_lanes(
            &cfg,
            "Eva",
            ModelPurpose::Reasoning,
            "sys",
            &[],
            "hi",
            &progress,
            64,
        );
        assert_eq!(reply2.tier_used, "vault-lane");
        assert_eq!(reply2.content, "ok from standin");
        assert!(!reply2.content.contains(vault_secret));

        stop.store(true, Ordering::Release);
        let _ = TcpStream::connect(addr);
        srv.join().expect("stand-in server thread should exit cleanly");

        let auths = seen_auth.lock().unwrap();
        assert_eq!(auths.len(), 4, "expected 2 probes + 2 chats, got: {auths:?}");
        assert!(auths[0].ends_with(env_secret), "probe 1 auth: {}", auths[0]);
        assert!(auths[1].ends_with(vault_secret), "probe 2 auth: {}", auths[1]);
        assert!(auths[2].ends_with(env_secret), "chat 1 auth: {}", auths[2]);
        assert!(auths[3].ends_with(vault_secret), "chat 2 auth: {}", auths[3]);

        let ev_joined = events.lock().unwrap().join("\n");
        assert!(!ev_joined.contains(env_secret), "env secret leaked in progress events!");
        assert!(!ev_joined.contains(vault_secret), "vault secret leaked in progress events!");
    }
}
