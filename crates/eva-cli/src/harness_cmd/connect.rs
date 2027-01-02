//! Which model `eva run` and `eva chat --local` talk to, and where a chat is saved.

use super::account::Account;
use super::progress::View;
use super::run::Failure;
use super::window::Target;
use super::{decode_session_model, encode_session_model, HarnessCommonArgs, EXIT_AUTH_ERROR};
use crate::front::models;
use crate::settings_cmd::{load_settings, EffectiveSettings, Provider, SettingsOverrides, ValueSource};
use crate::{eva_data_dir, format_models, ConfiguredLane, ENDPOINT_KEY_ENV};
use eva_agent::chats::{self, Refused};
use eva_doctor::LaneKeySource;
use eva_endpoints::{AuthState, DescribedEndpoint};
use eva_harness::{HarnessEvent, Held, Model, ModelProgress, Opened, Session, Workspace};
use eva_model_vertex::{
    ApiKeyTokenSource, RelayKeyTokenSource, ThinkingLevel, VertexClient, VertexConfig, VertexError,
    DEFAULT_ANSWER_BUDGET_TOKENS,
};
use eva_plugins::Vault;
use eva_router::{ApiKey, LaneKind};
use eva_turns::gauges::LiveMeter;
use eva_turns::Effort;
use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What other programs are told about who has a chat open.
pub(crate) const WHO: &str = "terminal";

const VERTEX_BASE_URL_ENV: &str = "EVA_VERTEX_BASE_URL";

pub(super) const NO_SERVER_FOUND_MSG: &str =
    "No running model server was found; start a local server (for example, Ollama or llama.cpp), point to one with --server <address>, use Gemini with an API key (eva lanes add gemini --service vertex --key-from-vault), or use a ChatGPT plan that Codex is signed in to (--account chatgpt).";

/// With Google credentials and nothing else set up, a Gemini model can answer once it is named.
/// Eva does not take a paid model that nobody named.
pub(super) fn name_a_gemini_model() -> String {
    let commands: Vec<String> = eva_model_vertex::GEMINI_CHOICES.iter().map(|model| format!("  eva run --model {model} \"your task\"")).collect();
    format!("No model was chosen. Your Google sign-in or service account has these. Name one:\n{}", commands.join("\n"))
}

/// Told a plain message about the model.
pub(super) type Notice = Arc<dyn Fn(&str) + Send + Sync>;

/// Who hears about the model while it is reached and while it answers.
pub(crate) struct Listens {
    pub(super) notice: Notice,
    pub(super) progress: Option<Arc<dyn Fn(ModelProgress) + Send + Sync>>,
    pub(super) gcloud_run: Option<eva_model_vertex::auth::GcloudRun>,
}

impl Listens {
    /// `notice` gets plain messages about the model, such as a retry or that it cannot use tools.
    pub(crate) fn new(notice: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self { notice: Arc::new(notice), progress: None, gcloud_run: None }
    }

    /// `meter` counts how far the model is with its answers.
    pub(crate) fn counted(self, meter: &LiveMeter) -> Self {
        Self { progress: Some(meter.on_progress()), ..self }
    }
}

/// Same-model API-key Vertex stand-in used if `gcloud` fails with a dead sign-in before output.
struct GoogleKeyFallback {
    key_lane: ConfiguredLane,
    elsewhere: Option<String>,
    on_notice: Notice,
}

/// A model that can answer now.
pub(crate) struct Connection {
    pub(crate) client: Arc<dyn Model>,
    /// Lazily opened API-key Vertex client once a dead `gcloud` sign-in fell back to the key.
    fallback_client: std::sync::OnceLock<VertexClient>,
    google_key_fallback: std::sync::Mutex<Option<GoogleKeyFallback>>,
    pub(crate) provider: Provider,
    pub(crate) model: String,
    /// Where it runs, for the opening line.
    pub(crate) place: String,
    /// What decides how much text the model gets to work with.
    pub(super) target: Target,
    /// Even a same-model preset is a deliberate choice. A pinned or resumed lane isn't.
    pub(crate) preset_active: bool,
    pub(crate) routes: eva_helpers::presets::Routes,
    /// Separate target only when the selected preset matches the primary.
    pub(super) worker: Option<Target>,
    /// What the start found out about that, for whoever asks next.
    pub(super) found: Mutex<Option<(Instant, eva_turns::Context)>>,
    /// Thinking level of a Vertex model.
    pub(crate) thinking: Option<ThinkingLevel>,
    /// How hard any other model thinks, and who chose that. `None` when nobody said which levels
    /// it takes.
    pub(crate) effort: Option<Effort>,
    pub(crate) settings: EffectiveSettings,
    /// What a later `--continue` needs to reach the same model.
    keep: BTreeMap<String, String>,
}

impl Connection {
    /// Whether this connection came from a configured lane or saved ChatGPT sign-in that `eva-d`
    /// can continue with the same model and billing.
    #[cfg(feature = "full")]
    pub(crate) fn has_background_lane(&self) -> bool {
        self.keep.contains_key("lane") || self.keep.contains_key("account")
    }

    pub(crate) fn active_model(&self) -> &dyn Model {
        match self.fallback_client.get() {
            Some(client) => client,
            None => self.client.as_ref(),
        }
    }

    /// When Google's `gcloud` sign-in failed before any output because it is missing or ran out,
    /// switch this connection to the same model's API key once per session and return the notice.
    pub(crate) fn fallback_to_google_key(&self, err: &eva_harness::HarnessError) -> Option<&'static str> {
        let note = eva_turns::google_key::notice(err)?;
        let fallback = self
            .google_key_fallback
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()?;
        let key = vertex_api_key_for(&fallback.key_lane, &crate::base::home_dir()).ok()?;
        let source = ApiKeyTokenSource::new(&key).ok()?;
        let location = if fallback.key_lane.reach.location.trim().is_empty() {
            "global".to_string()
        } else {
            fallback.key_lane.reach.location.clone()
        };
        let mut config = VertexConfig::new(fallback.key_lane.reach.project_id.clone(), self.model.clone())
            .with_location(location)
            .with_thinking_level(self.thinking.unwrap_or(self.settings.vertex_thinking_level.value));
        let room = &self.settings.vertex_thinking_room_tokens;
        if room.source != ValueSource::Default {
            config = config
                .with_answer_budget_tokens(DEFAULT_ANSWER_BUDGET_TOKENS)
                .with_thinking_room_tokens(room.value);
        }
        if let Some(url) = &fallback.elsewhere {
            config = config.with_base_url(url);
        }
        let client = VertexClient::new(config, Arc::new(source)).ok()?.with_on_notice({
            let on_notice = Arc::clone(&fallback.on_notice);
            move |notice| on_notice(notice)
        });
        let _ = self.fallback_client.set(client);
        Some(note)
    }

    /// Where the model answers, for a line that may be passed on: without the name of a project.
    fn whereabouts(&self) -> String {
        match (self.provider, self.keep.get("server")) {
            (Provider::Vertex, _) => "at Google Vertex AI".into(),
            (Provider::ChatGpt, _) => "through your ChatGPT plan".into(),
            (Provider::Local, Some(server)) if eva_harness::is_nearby(server) => format!("at home at {server}"),
            (Provider::Local, _) => format!("at {}", self.place),
        }
    }
}

/// A server of the person: near by its address, or without TLS, which no model service offers. The
/// name of a computer at home often says nothing, such as `gpu.example.com`.
fn is_own_server(url: &str) -> bool {
    eva_harness::is_nearby(url) || url.trim().get(..7).is_some_and(|start| start.eq_ignore_ascii_case("http://"))
}

fn at_home(lane: &ConfiguredLane) -> bool {
    lane.kind == "openai" && is_own_server(&lane.reach.base_url)
}

const STAYS_HOME: &str = "Eva does not go on with a hosted model by herself. Start your model, or name another one with --lane.";

fn saved_lane_gone(name: &str) -> Failure {
    unavailable(name, "model").into()
}

fn unavailable(name: &str, kind: &str) -> String {
    if name.is_empty() || name.starts_with('-') || !name.bytes().all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c)) {
        return format!("The {kind} saved for this conversation is unavailable. Choose another one with --lane.");
    }
    format!(
        "The {kind} saved for this conversation on \"{name}\" is off, missing or changed. \
         If eva lanes list shows it as off, run eva lanes on {name}. Otherwise choose another one with --lane."
    )
}

fn stay_home_error(err: Failure, own_server: bool, lanes: &[ConfiguredLane]) -> Failure {
    if own_server && lanes.iter().any(|l| usable(l) && !at_home(l)) {
        Failure { message: format!("{}\n{STAYS_HOME}", err.message), ..err }
    } else {
        err
    }
}

// A probe may have added the standard API path to a configured server.
fn same_lane_server(first: &str, second: &str) -> bool {
    fn base(address: &str) -> &str {
        let address = address.trim();
        if address.contains(['?', '#', '@']) {
            return address;
        }
        let base = address.trim_end_matches('/');
        base.strip_suffix("/v1").unwrap_or(base)
    }
    base(first) == base(second)
}

// Unlike the model picker, never treat a second loopback address as the same
// destination for the saved key. A different program can listen on it.
fn same_direct_server(explicit: Option<&str>, saved: Option<&Session>, provider: Option<Provider>) -> bool {
    let Some(given) = explicit else { return true };
    if provider == Some(Provider::Vertex) {
        return true;
    }
    let Some(settings) = saved.map(Session::settings) else { return false };
    if settings.get("lane").is_some_and(|l| !l.trim().is_empty()) {
        return false;
    }
    settings
        .get("server")
        .filter(|s| !s.trim().is_empty())
        .is_some_and(|prev| given == prev.trim())
}

/// Everything needed to call a model on an OpenAI-compatible server.
struct Server {
    base: String,
    model: String,
    key: Option<String>,
    key_env: Option<String>,
}

/// Find the model the flags, the saved chat, the settings and Eva's own order ask for.
pub(crate) fn connect(
    args: &HarnessCommonArgs,
    saved: Option<&Session>,
    listens: &Listens,
) -> Result<Connection, Failure> {
    let separate_place = args.server.is_some() || args.account.is_some() || args.provider.is_some()
        || args.project.is_some() || args.location.is_some() || args.key_env.is_some();
    // A pin selects just one model even if it happens to be the default preset's
    // primary. Only the folder UI passes a lane it resolved from a preset.
    let preset = if separate_place || saved.is_some() {
        None
    } else if args.lane.is_none() && args.model.is_none() {
        eva_helpers::presets::selected(&eva_data_dir(), args.preset.as_deref())?
    } else {
        args.folder_preset.clone().filter(|p| args.lane.as_deref() == Some(p.primary.as_str()))
    };
    let exact = preset.as_ref().map(|p| ("primary", p.primary.as_str()));
    let mut primary = connect_model(args, saved, listens, exact)?;
    primary.target.check_primary()?;
    primary.preset_active = preset.is_some();
    if let Some(preset) = preset.filter(|_| !args.no_workers) {
        if primary.keep.get("lane") == Some(&preset.primary) {
            let (lanes, _) = load_resume_lanes(&eva_data_dir())?;
            let configured = preset_lane(&lanes, "primary", &preset.primary)?;
            // A one-off model on the same account is a different choice.
            if configured.reach.model.is_empty() || configured.reach.model == primary.model {
                primary.routes = preset.resolve(|id| {
                    let lane = preset_lane(&lanes, "specialist", id)?;
                    worker_target(lane, listens).map(|target| target.lane)
                })?;
                let Some(worker) = preset.worker_for(&preset.primary) else {return Ok(primary)};
                let lane = preset_lane(&lanes, "worker", worker)?;
                primary.worker = Some(worker_target(lane, listens)
                    .map_err(|why| Failure { message: format!("Could not use worker {worker}. {}", why.message), ..why })?);
            }
        }
    }
    Ok(primary)
}

/// A known API endpoint needs no network probe or throwaway client for a
/// worker that may never start. Discovery and Vertex reuse normal sign-in.
pub(super) fn worker_target(lane: &ConfiguredLane, listens: &Listens) -> Result<Target, Failure> {
    let reach = &lane.reach;
    if lane.kind == "openai" && !reach.model.is_empty() && reach.base_url.trim_end_matches('/').ends_with("/v1") {
        let base = eva_endpoints::normalise_address(&reach.base_url).map_err(|why| why.to_string())?;
        let server = Server { base, model: reach.model.clone(), key: lane_key(lane)?, key_env: None };
        return Ok(Target::new(Some(&lane.id), on_server(server, Some(lane)).kind, None)
            .timeout(reach.timeout_secs)
            .policy(reach.policy.as_ref())
            .thinking(reach.thinking_level.clone())
            .called(models::called(Some(lane), &reach.model)));
    }
    connect_model(&HarnessCommonArgs::default(), None, listens, Some(("worker", &lane.id))).map(|c| c.target)
}

/// Resolve a preset ID only in configured, enabled lanes. A matching display name or
/// a different account from the Models page must never replace a missing lane.
fn connect_model(
    args: &HarnessCommonArgs,
    saved: Option<&Session>,
    listens: &Listens,
    exact: Option<(&str, &str)>,
) -> Result<Connection, Failure> {
    eva_turns::keep_facts_in(&eva_data_dir());
    let (saved_provider, saved_model) =
        match saved.and_then(Session::model).map(str::trim).filter(|s| !s.is_empty() && *s != chats::NO_MODEL) {
            Some(raw) => {
                let (provider, model) = decode_session_model(raw);
                (Some(provider), Some(model.to_string()))
            }
            None => (None, None),
        };
    let explicit_server = args.server.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let server_given = explicit_server.is_some();
    // Another provider, lane, or different server than before starts from that one's own settings.
    let same_place = args.lane.is_none()
        && args.account.is_none()
        && args.provider.is_none_or(|p| Some(p) == saved_provider)
        && same_direct_server(explicit_server, saved, args.provider);
    let kept = |name: &str| {
        let value = saved.filter(|_| same_place)?.settings().get(name)?;
        Some(value.clone()).filter(|v| !v.is_empty())
    };
    let key_env = args
        .key_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| kept("key_env").filter(|_| kept("lane").is_none() && kept("server").is_some()));
    // `auto` is the same wish under another name. A bad saved level is ignored so old chats still open.
    let saved_thinking = kept("thinking").filter(|level| {
        let l = level.trim().to_ascii_lowercase();
        matches!(l.as_str(), "" | "auto" | "default") || eva_router::EFFORT_LEVELS.contains(&l.as_str())
    });
    let thinking = args.thinking.clone().or(saved_thinking)
        .map(|level| if level.trim().eq_ignore_ascii_case("auto") { "default".into() } else { level });
    let mut settings = load_settings(&SettingsOverrides {
        provider: args.provider,
        // Only older sessions have it.
        project: args.project.clone().or_else(|| kept("project")),
        location: args.location.clone().or_else(|| kept("location")),
        model: args.model.clone(),
        thinking,
        session_provider: saved_provider,
        session_model: saved_model.clone(),
    })
    .map_err(|message| Failure::new(super::run::EXIT_BAD_ARGUMENTS, message))?;

    if args.account.is_some() {
        settings.provider.value = Provider::ChatGpt;
        settings.provider.source = ValueSource::Flag;
    }

    // A server that was named now is asked, also when the conversation had a model of a service.
    if server_given && args.provider.is_none() && args.account.is_none() {
        settings.provider.value = Provider::Local;
        settings.provider.source = ValueSource::Flag;
    }
    let (lanes, of_file) = if !server_given || args.lane.is_some() {
        load_resume_lanes(&eva_data_dir())?
    } else {
        (Vec::new(), 0)
    };
    let mut lane = if let Some((role, id)) = exact {
        Some(preset_lane(&lanes, role, id)?)
    } else {
        match (&args.lane, kept("lane")) {
            (Some(wanted), _) => Some(find_lane(&lanes, wanted)?),
            (None, Some(id)) => lanes.iter().find(|l| l.id == id && usable(l)),
            (None, None) => None,
        }
    };
    let saved_binding = saved.filter(|_| same_place).map(SavedLaneBinding::of_session);
    // Another sign-in is another account and another bill, so nobody changes to it without a word.
    let other_asked = args.project.is_some() || args.provider.is_some() || server_given;
    if let Some(binding) = saved_binding.as_ref() {
        if args.lane.is_none() && args.account.is_none() && !other_asked {
            if let Some(why) = saved_lane_binding_error(binding, &lanes) {
                return Err(why.into());
            }
        } else if let Some(saved_lane) = lane {
            if let Some(why) = saved_lane_changed_error(binding, saved_lane) {
                return Err(why.into());
            }
        }
    }
    let explicit_lane = lane.is_some();
    let own_model = args.model.clone().or_else(|| saved_model.clone().filter(|_| same_place && saved_provider == Some(settings.provider.value)));
    let has_live_key = |l: &ConfiguredLane| lane_key(l).ok().flatten().is_some_and(|k| !k.trim().is_empty());

    // Nothing was chosen anywhere: go through the lanes in Eva's order.
    let undecided = lane.is_none() && !server_given && settings.provider.source == ValueSource::Default;
    let mut failed: Option<Failure> = None;
    // A model at home that does not answer is no reason to send the conversation to a service.
    let mut home_is_silent = false;
    let mut stays_home = false;
    if undecided {
        let project_asked = matches!(settings.vertex_project.source, ValueSource::Flag | ValueSource::Session);
        for next in automatic_lanes(&lanes, of_file) {
            // A model name can be offered both locally and by a paid service.
            if home_is_silent && !(next.kind == "openai" && eva_harness::is_nearby(&next.reach.base_url)) {
                stays_home = true;
                continue;
            }
            if next.kind == "vertex" {
                if project_asked && next.key_spec.is_some() {
                    continue;
                }
                lane = Some(promote_live_saved_google_key(next, &lanes[of_file..], project_asked, &has_live_key));
                break;
            }
            match on_lane(next, own_model.as_deref()) {
                Ok(found) => return ready(args, found, Some(next), settings, listens),
                Err(e) => {
                    home_is_silent |= at_home(next);
                    failed = failed.or(Some(e));
                }
            }
        }
    }
    // Without a lane, a Gemini model that was named belongs to the Google credentials of this computer.
    let on_google = undecided && lane.is_none() && failed.is_none() && eva_router::cached_google_credentials(Some(&crate::base::home_dir()));
    let by_name = on_google && args.model.as_deref().is_some_and(|model| eva_model_vertex::is_listed(model));
    if by_name {
        settings.provider.value = Provider::Vertex;
        settings.vertex_model.value = args.model.clone();
    }
    if let Some(lane) = lane {
        settings.provider.value = match lane.kind.as_str() {
            "vertex" => Provider::Vertex,
            "codex" => Provider::ChatGpt,
            _ => Provider::Local,
        };
    }
    match settings.provider.value {
        Provider::Vertex => {
            let chosen = explicit_lane;
            let picked = lane.is_some();
            // A project that was asked for now means the Google Cloud sign-in. One of settings.toml
            // only belongs to it, and the first lane says which sign-in is used.
            // A conversation that began with that sign-in stays with it.
            let began_with_sign_in = saved_provider == Some(Provider::Vertex) && same_place && kept("sign_in").is_none();
            // Google's own programs take the project from there, too.
            if settings.vertex_project.value.is_none() && !picked && (began_with_sign_in || by_name || args.provider == Some(Provider::Vertex)) {
                settings.vertex_project.value = models::project_of_environment();
            }
            let project_asked = matches!(settings.vertex_project.source, ValueSource::Flag | ValueSource::Session)
                || began_with_sign_in && settings.vertex_project.value.is_some();
            let lane = lane.or_else(|| {
                select_default_vertex_lane(&lanes[..of_file], &lanes[of_file..], project_asked, &has_live_key)
            });
            let key_lane = lane.filter(|l| (chosen || !project_asked) && crate::lane_uses_api_key(l));
            let sa_lane = lane.filter(|l| (chosen || !project_asked) && crate::lane_credentials_file(l).is_some());
            if let Some(lane) = lane {
                let own_place = key_lane.is_some() || sa_lane.is_some();
                fill_from_lane(&mut settings, lane, chosen, own_place)?;
            }
            if saved.is_some() && settings.vertex_project.value.is_none() && key_lane.is_none() && sa_lane.is_none() {
                return Err(PROJECT_NOT_KEPT.to_string().into());
            }
            // A preset names the whole lineup, including the billing account.
            let stand_in_key = if exact.is_none() && key_lane.is_none() && sa_lane.is_none() && !project_asked {
                let model_name = settings.vertex_model.value.as_deref().unwrap_or("");
                let project_name = settings.vertex_project.value.as_deref().unwrap_or("");
                let level = settings.vertex_thinking_level.value.as_api_str().unwrap_or("");
                crate::google_signin::find_key_stand_in(
                    &eva_data_dir(),
                    lane.map(|l| l.id.as_str()),
                    project_name,
                    model_name,
                    level,
                    &lanes,
                )
            } else {
                None
            };
            on_vertex(
                args,
                settings,
                lane.filter(|_| picked).or(key_lane).or(sa_lane),
                key_lane,
                sa_lane,
                stand_in_key,
                listens,
            )
        }
        Provider::ChatGpt => {
            if let Some(lane) = lane {
                return ready(args, on_lane(lane, own_model.as_deref())?, Some(lane), settings, listens);
            }
            if let Some(name) = kept("lane") {
                return Err(saved_lane_gone(&name));
            }
            let found = match args.account.clone().or_else(|| kept("account")) {
                Some(name) => on_account(&Account::named(&name)?, own_model.as_deref().unwrap_or(""))?,
                None => on_any_account(own_model.as_deref().unwrap_or(""))?,
            };
            ready(args, found, None, settings, listens)
        }
        Provider::Local => {
            if let Some(lane) = lane {
                let found = on_lane(lane, own_model.as_deref())
                    .map_err(|e| stay_home_error(e, args.lane.is_none() && at_home(lane), &lanes))?;
                return ready(args, found, Some(lane), settings, listens);
            }
            if let Some(name) = kept("lane").filter(|_| !server_given) {
                let own = kept("server").is_some_and(|s| is_own_server(&s));
                return Err(stay_home_error(saved_lane_gone(&name), own, &lanes));
            }
            if let Some(kept) = kept("server").filter(|_| !server_given) {
                return match resolve_endpoint_and_model(Some(&kept), own_model.as_deref(), key_env.as_deref()).and_then(answers) {
                    Ok(server) => ready(args, on_server(server, None), None, settings, listens),
                    Err(e) => Err(stay_home_error(e, is_own_server(&kept), &lanes)),
                };
            }
            if !server_given && !undecided {
                for lane in lanes.iter().filter(|l| l.kind == "openai" && !l.reach.legacy_local) {
                    // Provider::Local also represents remote OpenAI-compatible
                    // servers in saved sessions. Only a named server or lane,
                    // not --provider local alone, opts into one of those.
                    if !eva_harness::is_nearby(&lane.reach.base_url) {
                        stays_home = true;
                        continue;
                    }
                    match lane_server(lane, own_model.as_deref()) {
                        Ok(server) => return ready(args, on_server(server, Some(lane)), Some(lane), settings, listens),
                        Err(e) => failed = failed.or(Some(e)),
                    }
                }
            }
            let found = match resolve_endpoint_and_model(args.server.as_deref(), own_model.as_deref(), key_env.as_deref()) {
                Ok(server) => on_server(server, None),
                Err(e) if stays_home && failed.is_some() => {
                    let why = failed.unwrap_or(e);
                    return Err(Failure { message: format!("{}\n{STAYS_HOME}", why.message), ..why });
                }
                Err(e) if undecided && e.message == NO_SERVER_FOUND_MSG => match failed {
                    Some(lane) => return Err(lane),
                    // Nothing is set up and nothing runs here, but there may be a ChatGPT sign-in.
                    None => on_any_account(own_model.as_deref().unwrap_or(""))
                        .map_err(|_| if on_google && args.model.is_none() { name_a_gemini_model().into() } else { e })?,
                },
                Err(e) => return Err(e),
            };
            ready(args, found, None, settings, listens)
        }
    }
}

/// Reach exactly the model that `args` name, and find out whether it is there. Nothing else is
/// tried when it is not.
pub(crate) fn reach(args: &HarnessCommonArgs, listens: &Listens) -> Result<Connection, Failure> {
    if let (Some(server), Some(model)) = (&args.server, &args.model) {
        if args.provider != Some(Provider::Vertex) {
            answers(resolve_endpoint_and_model(Some(server), Some(model), args.key_env.as_deref())?)?;
        }
    }
    connect(args, None, listens)
}

/// The model of `eva run`: the one that the options or the saved conversation name, or the one the
/// person chose last here. One line says which one it is, unless the options name its place.
pub(super) fn connect_run(args: &HarnessCommonArgs, saved: Option<&Session>, listens: &Listens, view: View) -> Result<Connection, Failure> {
    let run = crate::front::run_model(&eva_data_dir(), args);
    let connection = if run.chosen {
        reach(&run.args, listens).map_err(|failure| Failure {
            message: format!("{}\nThis is the model that was chosen last in this folder, and Eva takes no other one by herself. Start it, or name another one with --lane or --server.", failure.message),
            ..failure
        })?
    } else {
        connect(args, saved, listens)?
    };
    let gone = run.gone.map(|name| format!("{name}, chosen last in this folder, is not set up any more. "));
    // Nothing of the task was sent yet. Whoever chose a model at home did not choose a service.
    if let Some(gone) = gone.as_ref().filter(|_| !(connection.provider == Provider::Local && connection.keep.get("server").is_some_and(|server| is_own_server(server)))) {
        return Err(Failure::from(format!("{gone}Eva takes no hosted model in its place by herself. Choose one in `eva` with Ctrl+X, or name one with --lane or --server.")));
    }
    // A program that reads events is told only when it is another model than the chosen one. The name
    // of an account does not say which model answers, nor that it is a service.
    let says = view != View::Events && args.lane.is_none() && args.server.is_none();
    if says || gone.is_some() || run.by_key {
        let chosen = if run.chosen { ", as chosen last in this folder" } else { "" };
        let by_key = if run.by_key {
            let how = if connection.keep.get("sign_in").map(String::as_str) == Some(BY_SERVICE_ACCOUNT) {
                "service account"
            } else {
                "API key"
            };
            format!("The Google sign-in that was chosen here is not on this computer any more, so your {how} answers. ")
        } else {
            String::new()
        };
        let _ = view.note(&format!("{}{by_key}The model is {}, {}{chosen}.", gone.unwrap_or_default(), connection.model, connection.whereabouts()));
    }
    Ok(connection)
}

/// How a session on Vertex AI signed in, when it was not with the Google Cloud sign-in.
pub(crate) const BY_KEY: &str = "api_key";
pub(crate) const BY_SERVICE_ACCOUNT: &str = "service_account";
const PROJECT_NOT_KEPT: &str = "A session does not keep the name of its Google Cloud project. Add --project <id>, or set it once with: eva settings set vertex.project <id>";

/// Recorded lane/host/account binding of a saved conversation so resumption never silently routes
/// prior chat data, metadata, or auto-titles to a different destination.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct SavedLaneBinding {
    pub(crate) provider: Option<Provider>,
    pub(crate) lane: Option<String>,
    pub(crate) server: Option<String>,
    pub(crate) sign_in: Option<String>,
}

impl SavedLaneBinding {
    pub(crate) fn of_session(session: &Session) -> Self {
        let kept = |name: &str| {
            session
                .settings()
                .get(name)
                .map(|v| v.trim())
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        if kept("program").is_some() {
            return Self::default();
        }
        let provider = session
            .model()
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != chats::NO_MODEL)
            .map(|raw| decode_session_model(raw).0);
        Self {
            provider,
            lane: kept("lane"),
            server: kept("server"),
            sign_in: kept("sign_in"),
        }
    }

    pub(crate) fn is_bound(&self) -> bool {
        self.lane.is_some() || self.sign_in.is_some()
    }

    pub(crate) fn matches_connection(&self, conn: &Connection) -> bool {
        if let Some(provider) = self.provider {
            if conn.provider != provider {
                return false;
            }
        }
        if let Some(lane) = self.lane.as_deref() {
            if conn.keep.get("lane").map(String::as_str) != Some(lane) {
                return false;
            }
        }
        if self.provider == Some(Provider::Local) {
            if let Some(saved_server) = self.server.as_deref() {
                if !conn
                    .keep
                    .get("server")
                    .is_some_and(|live| same_lane_server(saved_server, live))
                {
                    return false;
                }
            }
        }
        if self.provider == Some(Provider::Vertex)
            && conn.keep.get("sign_in").map(String::as_str) != self.sign_in.as_deref()
        {
            return false;
        }
        true
    }
}

/// Load configured lanes from `eva.toml` plus Models-page saved Google and account lanes.
/// Returns `(lanes, of_file)` where `lanes[..of_file]` come from `eva.toml` / `settings.toml`.
pub(crate) fn load_resume_lanes(data: &Path) -> Result<(Vec<ConfiguredLane>, usize), String> {
    let mut lanes = crate::terminal_lanes(data)?;
    let of_file = lanes.len();
    // Those of the page Models count when somebody names them, or when there is nothing else.
    lanes.extend(crate::front::google::saved(data));
    let (accounts, reserved) = crate::front::accounts::saved_and_ids(data);
    for lane in &mut lanes[..of_file] {
        if let Some(policy) = &mut lane.reach.policy {
            policy.preset_eligible &= reserved.as_ref().is_some_and(|ids| !ids.contains(&lane.id));
        }
    }
    lanes.extend(accounts);
    Ok((lanes, of_file))
}

/// An old local endpoint can be selected explicitly, never as a new fallback.
fn automatic_lanes(lanes: &[ConfiguredLane], of_file: usize) -> impl Iterator<Item = &ConfiguredLane> {
    let automatic = |l: &ConfiguredLane| !l.reach.legacy_local && usable(l);
    let file = &lanes[..of_file];
    let order = if file.iter().any(automatic) { file } else { lanes };
    order.iter().filter(move |l| automatic(l))
}

/// Whether a matched lane no longer matches the provider, host, or Google sign-in mode recorded
/// for a saved conversation.
pub(crate) fn saved_lane_changed_error(
    binding: &SavedLaneBinding,
    saved_lane: &ConfiguredLane,
) -> Option<String> {
    // A lane name can be reused for another provider, machine, or Google sign-in mode.
    let changed = match binding.provider {
        Some(Provider::ChatGpt) => saved_lane.kind != "codex",
        Some(Provider::Local) => {
            saved_lane.kind != "openai"
                || binding
                    .server
                    .as_deref()
                    .is_some_and(|url| !same_lane_server(url, &saved_lane.reach.base_url))
        }
        Some(Provider::Vertex) => {
            saved_lane.kind != "vertex"
                || (binding.sign_in.is_none()
                    && (crate::lane_uses_api_key(saved_lane)
                        || crate::lane_credentials_file(saved_lane).is_some()
                        || !saved_lane.reach.inline_key.is_empty()))
        }
        None => false,
    };
    changed.then(|| {
        "The connection saved for this conversation has changed. Choose where to send it with --lane."
            .to_string()
    })
}

/// Check whether resuming a conversation with `binding` against `lanes` can honor its saved lane
/// and sign-in mode without silently sending chat data to another host, transport, or account.
pub(crate) fn saved_lane_binding_error(
    binding: &SavedLaneBinding,
    lanes: &[ConfiguredLane],
) -> Option<String> {
    if !binding.is_bound() {
        return None;
    }
    let matched = binding
        .lane
        .as_deref()
        .and_then(|id| lanes.iter().find(|l| l.id == id && usable(l)));
    if let Some(why) = saved_vertex_lane_error(
        binding.provider,
        binding.sign_in.as_deref(),
        binding.lane.as_deref(),
        matched,
    ) {
        return Some(why);
    }
    if let Some(saved_lane) = matched {
        if let Some(why) = saved_lane_changed_error(binding, saved_lane) {
            return Some(why);
        }
    } else if let Some(name) = binding.lane.as_deref() {
        let own = binding.provider == Some(Provider::Local)
            && binding.server.as_deref().is_some_and(is_own_server);
        return Some(stay_home_error(saved_lane_gone(name), own, lanes).message);
    }
    None
}

/// Whether a saved Vertex conversation's explicit lane or sign-in mode can no longer be honored
/// without silently switching to another sign-in, project, or API key.
pub(crate) fn saved_vertex_lane_error(
    saved_provider: Option<Provider>,
    sign_in: Option<&str>,
    saved_lane_id: Option<&str>,
    lane: Option<&ConfiguredLane>,
) -> Option<String> {
    let name = saved_lane_id.unwrap_or_default();
    let kind = match sign_in {
        Some(BY_KEY) if !lane.is_some_and(crate::lane_uses_api_key) => "Google API key",
        Some(BY_SERVICE_ACCOUNT) if !lane.is_some_and(|l| crate::lane_credentials_file(l).is_some()) => "Google service account",
        _ if saved_provider == Some(Provider::Vertex) && !name.is_empty() && lane.is_none() => "Google model",
        _ => return None,
    };
    Some(unavailable(name, kind))
}

/// Return the first live saved Models API key lane (whose key is actually readable and non-empty).
fn live_saved_google_key<'a>(
    saved: &'a [ConfiguredLane],
    has_live_key: &dyn Fn(&ConfiguredLane) -> bool,
) -> Option<&'a ConfiguredLane> {
    saved.iter().find(|l| {
        l.kind == "vertex" && usable(l) && crate::lane_uses_api_key(l) && has_live_key(l)
    })
}

/// When default lane selection lands on a bare personal Google sign-in lane, promote a live saved
/// Models API key ahead of it without disturbing explicit project choices or other providers.
fn promote_live_saved_google_key<'a>(
    next: &'a ConfiguredLane,
    saved: &'a [ConfiguredLane],
    project_asked: bool,
    has_live_key: &dyn Fn(&ConfiguredLane) -> bool,
) -> &'a ConfiguredLane {
    if next.kind == "vertex" && next.key_spec.is_none() && !project_asked {
        live_saved_google_key(saved, has_live_key).unwrap_or(next)
    } else {
        next
    }
}

/// Choose the default Vertex lane when `Provider::Vertex` was selected without an explicit `--lane`:
/// 1. Any lasting Vertex lane (key or service account) from `eva.toml` (already ordered first).
/// 2. Any live saved Models API key (when no Google Cloud project was explicitly requested).
/// 3. Any bare Vertex sign-in lane from `eva.toml`.
fn select_default_vertex_lane<'a>(
    file_lanes: &'a [ConfiguredLane],
    saved_lanes: &'a [ConfiguredLane],
    project_asked: bool,
    has_live_key: &dyn Fn(&ConfiguredLane) -> bool,
) -> Option<&'a ConfiguredLane> {
    let google = || file_lanes.iter().filter(|l| l.kind == "vertex" && usable(l));
    if project_asked {
        return google().find(|l| l.key_spec.is_none());
    }
    google()
        .find(|l| l.key_spec.is_some())
        .or_else(|| live_saved_google_key(saved_lanes, has_live_key))
        .or_else(|| google().next())
}

/// Build a Vertex `ApiKey` for `lane` without materializing file-backed keys into memory and
/// without ever treating a service-account JSON file as an API key.
fn vertex_api_key_for(lane: &ConfiguredLane, home: &Path) -> Result<ApiKey, Failure> {
    if !crate::lane_uses_api_key(lane) && lane.reach.inline_key.is_empty() {
        return Err(Failure::new(
            EXIT_AUTH_ERROR,
            format!("{} is not configured with a Vertex API key.", lane.label),
        ));
    }
    match lane.key_spec.as_ref().map(|s| &s.source) {
        Some(LaneKeySource::KeyFile(raw)) => Ok(ApiKey::from_file(
            crate::lanes_cmd::prepare_google_file(crate::lanes_cmd::GoogleFileKind::ApiKey, raw, home)
                .map_err(|why| Failure::new(EXIT_AUTH_ERROR, why))?
                .expanded,
        )),
        Some(LaneKeySource::CredentialsFile(_)) => Err(Failure::new(
            EXIT_AUTH_ERROR,
            format!("{} uses a Google service account file, not an API key.", lane.label),
        )),
        _ => Ok(ApiKey::new(lane_key(lane)?.unwrap_or_default())),
    }
}

/// Lanes that this command can talk to by itself.
pub(crate) fn usable(lane: &ConfiguredLane) -> bool {
    if lane.reach.policy.as_ref().is_some_and(|p| {
        !p.purposes.is_empty() && !p.purposes.contains(&eva_router::ModelPurpose::Reasoning)
    }) {
        return false;
    }
    lane.kind == "vertex" && (!lane.reach.project_id.is_empty() || lane.key_spec.is_some())
        || lane.kind == "openai" && !lane.reach.base_url.is_empty()
        || lane.kind == "codex"
}

pub(crate) fn preset_lane<'a>(lanes: &'a [ConfiguredLane], role: &str, id: &str) -> Result<&'a ConfiguredLane, String> {
    let mut matched = lanes.iter().filter(|l| l.id == id);
    match (matched.next(), matched.next()) {
        (Some(lane), None) if usable(lane) && lane.reach.policy.as_ref().is_some_and(|p| p.preset_eligible) => Ok(lane),
        _ => Err(format!("The Native preset needs one enabled {role} lane with ID \"{id}\", a model and permission to answer. Check eva lanes order and eva native list.")),
    }
}

fn find_lane<'a>(lanes: &'a [ConfiguredLane], wanted: &str) -> Result<&'a ConfiguredLane, String> {
    let wanted = wanted.trim();
    // A saved ID must not be redirected to a different provider by its label.
    let unique = |matches: &dyn Fn(&ConfiguredLane) -> bool| {
        let mut found = lanes.iter().filter(|l| matches(l));
        let first = found.next();
        if found.next().is_some() {
            return Err(format!("More than one lane matches \"{wanted}\". Give each a unique ID and choose one with --lane."));
        }
        Ok(first)
    };
    let selected = match unique(&|l| l.id == wanted)? {
        Some(exact) => Some(exact),
        None => match unique(&|l| l.id.eq_ignore_ascii_case(wanted))? {
            Some(id) => Some(id),
            None => unique(&|l| l.label.eq_ignore_ascii_case(wanted))?,
        },
    };
    match selected {
        Some(lane) if usable(lane) => Ok(lane),
        Some(lane) if lane.kind == "cli" => Err(format!("The lane \"{}\" runs another program. Choose it directly with /model or --model.", lane.label)),
        Some(lane) => Err(format!("The lane \"{}\" cannot answer here. Check its address, sign-in and purposes in eva.toml.", lane.label)),
        None => {
            let ids: Vec<&str> = lanes.iter().filter(|l| usable(l)).map(|l| l.id.as_str()).collect();
            let known = if ids.is_empty() { "None is set up. See eva lanes.".to_string() } else { format!("Choose one of: {}.", ids.join(", ")) };
            Err(format!("There is no lane called \"{wanted}\". {known}"))
        }
    }
}

pub(crate) fn lane_key(lane: &ConfiguredLane) -> Result<Option<String>, Failure> {
    if lane.reach.legacy_local {
        return Ok(None);
    }
    let missing = |what: &str| Failure::new(EXIT_AUTH_ERROR, format!("{} needs its key: {what} is not set.", lane.label));
    match lane.key_spec.as_ref().map(|spec| &spec.source) {
        Some(LaneKeySource::EnvVar(name)) => {
            crate::env_or_secret(&eva_data_dir(), name).map(Some).ok_or_else(|| missing(name))
        }
        Some(LaneKeySource::Vault(name)) => crate::base::CliVault::open(&eva_data_dir())
            .get(eva_plugins::VAULT_SERVICE, name)
            .map_err(|e| match e {
                eva_plugins::VaultError::Backend(why) => format!("Could not read the key of {}: {why}", lane.label).into(),
                _ => missing(name),
            })?
            .filter(|v| !v.trim().is_empty())
            .map(Some)
            .ok_or_else(|| missing(name)),
        Some(LaneKeySource::KeyFile(raw)) => {
            eva_router::read_api_key_file(raw, Some(&crate::base::home_dir()))
                .map(|key| Some(key.expose().to_string()))
                .map_err(|why| Failure::new(EXIT_AUTH_ERROR, why))
        }
        Some(LaneKeySource::CredentialsFile(_)) => Ok(None),
        Some(LaneKeySource::InlinePresent) | None => {
            let key = Some(lane.reach.inline_key.clone()).filter(|k| !k.is_empty());
            #[cfg(feature = "full")]
            let key = key.or_else(|| crate::serve_cmd::managed_server_key_for_url(&eva_data_dir(), &lane.reach.base_url));
            Ok(key)
        }
    }
}

fn on_lane(lane: &ConfiguredLane, model: Option<&str>) -> Result<Found, Failure> {
    if lane.kind != "codex" {
        return Ok(on_server(lane_server(lane, model)?, Some(lane)));
    }
    let mut found = on_account(&Account::usual(&lane.reach.bin), model.unwrap_or(&lane.reach.model))?;
    // The lane finds the sign-in again.
    found.keep.clear();
    Ok(found)
}

fn lane_server(lane: &ConfiguredLane, model: Option<&str>) -> Result<Server, Failure> {
    let key = lane_key(lane)?;
    let found = eva_endpoints::probe(&lane.reach.base_url, key.as_deref().unwrap_or(""))
        .map_err(|e| format!("{} does not answer: {e}", lane.label))?;
    if lane.reach.legacy_local {
        let wanted = model.map(str::trim).filter(|m| !m.is_empty()).unwrap_or(&lane.reach.model);
        if !found.models.iter().any(|m| m.id == wanted) {
            return Err(format!("{} does not list model \"{wanted}\". Check the local server or choose another model.", lane.label).into());
        }
    }
    let model = match model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => {
            // The name that stands in the settings can be another one than the server lists.
            if m != lane.reach.model && !found.models.is_empty() && found.models.len() < 500 {
                let own = eva_router::is_own_server(&found.base);
                let known = found.models.iter().any(|info| {
                    info.id == m || (!own && m.rsplit_once(':').is_some_and(|(base, _)| info.id == base))
                });
                if !known {
                    let offered: Vec<&str> = found.models.iter().take(5).map(|info| info.id.as_str()).collect();
                    let more = found.models.len().saturating_sub(offered.len());
                    let suffix = if more > 0 { format!(" (+{more} more)") } else { String::new() };
                    return Err(format!("{} does not have model \"{m}\". Offered: {}{suffix}.", lane.label, offered.join(", ")).into());
                }
            }
            m.to_string()
        }
        None if !lane.reach.model.is_empty() => lane.reach.model.clone(),
        None => pick_first_model(&found)?,
    };
    Ok(Server { base: found.base, model, key, key_env: None })
}

/// Keep `server` only when something answers there.
fn answers(server: Server) -> Result<Server, Failure> {
    eva_endpoints::probe(&server.base, server.key.as_deref().unwrap_or("")).map_err(|e| e.to_string())?;
    Ok(server)
}

/// A model that was found, before Eva knows what it holds and how hard it thinks.
struct Found {
    provider: Provider,
    kind: LaneKind,
    place: String,
    /// What a later `--continue` needs to find it again.
    keep: BTreeMap<String, String>,
}

fn on_server(server: Server, lane: Option<&ConfiguredLane>) -> Found {
    let mut keep = BTreeMap::from([("server".to_string(), server.base.clone())]);
    if lane.is_none() {
        if let Some(name) = server.key_env {
            keep.insert("key_env".into(), name);
        }
    }
    Found {
        provider: Provider::Local,
        place: lane.map_or_else(|| server.base.clone(), |l| format!("{} ({})", l.label, server.base)),
        keep,
        kind: LaneKind::OpenAi {
            base_url: server.base,
            model: server.model,
            api_key: server.key.unwrap_or_default(),
            service: String::new(),
        },
    }
}

fn on_account(account: &Account, model: &str) -> Result<Found, Failure> {
    Ok(Found {
        provider: Provider::ChatGpt,
        kind: account.lane(model)?,
        place: account.place(),
        keep: BTreeMap::from([("account".to_string(), account.id.clone())]),
    })
}

/// The ChatGPT sign-in when nobody named one: that of Codex, or else Eva's own.
fn on_any_account(model: &str) -> Result<Found, Failure> {
    on_account(&Account::usual(""), model).or_else(|why| match Account::first_own() {
        Some(own) => on_account(&own, model),
        None => Err(why),
    })
}

/// A server or a ChatGPT sign-in, with the window, the answers and the thinking level that fit it.
fn ready(
    args: &HarnessCommonArgs,
    found: Found,
    lane: Option<&ConfiguredLane>,
    settings: EffectiveSettings,
    listens: &Listens,
) -> Result<Connection, Failure> {
    let Found { provider, kind, place, mut keep } = found;
    let target = Target::new(lane.map(|l| l.id.as_str()), kind, args.window)
        .policy(lane.and_then(|l| l.reach.policy.as_ref()))
        .timeout(lane.and_then(|l| l.reach.timeout_secs));
    let level = own_level(&settings, lane, target.is_own_server());
    let target = target.thinking(level);
    let model = target.prepare(listens)?;
    if settings.local_thinking_level.source == ValueSource::Flag {
        // What was asked for, so that another model at this place gets its own nearest level.
        keep.insert("thinking".into(), settings.local_thinking_level.value.clone());
    }
    if let Some(lane) = lane {
        keep.insert("lane".into(), lane.id.clone());
    }
    Ok(Connection {
        routes: Default::default(),
        preset_active: false,
        worker: None,
        client: Arc::from(model.model),
        fallback_client: std::sync::OnceLock::new(),
        google_key_fallback: std::sync::Mutex::new(None),
        provider,
        target: target.called(models::called(lane, &model.model_id)),
        found: Mutex::new(Some((Instant::now(), model.context))),
        model: model.model_id,
        place,
        thinking: None,
        effort: Some(model.effort),
        settings,
        keep,
    })
}

/// The level a person chose for this chat, for the lane, or in settings.toml for their own
/// server. Empty when nobody chose one.
fn own_level(settings: &EffectiveSettings, lane: Option<&ConfiguredLane>, own_server: bool) -> String {
    let set = &settings.local_thinking_level;
    let lane = lane.map(|l| l.reach.thinking_level.trim()).filter(|level| !level.is_empty());
    match lane {
        _ if set.source == ValueSource::Flag => set.value.clone(),
        Some(level) => level.to_string(),
        None if own_server => set.value.clone(),
        None => String::new(),
    }
}

/// Take from the lane what is not set. A lane that was chosen also wins over settings.toml, and so
/// does the place of a key: the project and region there belong to the Google Cloud sign-in.
fn fill_from_lane(settings: &mut EffectiveSettings, lane: &ConfiguredLane, chosen: bool, own_place: bool) -> Result<(), String> {
    let open_for = |wins: bool, source: ValueSource| source == ValueSource::Default || wins && source == ValueSource::SettingsFile;
    let open = |source| open_for(chosen, source);
    let reach = &lane.reach;
    if open_for(chosen || own_place, settings.vertex_project.source) && (own_place || !reach.project_id.is_empty()) {
        settings.vertex_project.value = Some(reach.project_id.clone()).filter(|p| !p.is_empty());
    }
    if open_for(chosen || own_place, settings.vertex_location.source) && (own_place || !reach.location.is_empty()) {
        settings.vertex_location.value = if reach.location.is_empty() { "global" } else { &reach.location }.to_string();
    }
    if open(settings.vertex_model.source) && !reach.model.is_empty() {
        settings.vertex_model.value = Some(reach.model.clone());
    }
    if open(settings.vertex_thinking_level.source) && !reach.thinking_level.is_empty() {
        settings.vertex_thinking_level.value =
            ThinkingLevel::parse(&reach.thinking_level).map_err(|e| format!("{}: {e}", lane.label))?;
    }
    Ok(())
}

fn vertex_failure(err: VertexError) -> Failure {
    if err.is_auth_error() {
        Failure::new(EXIT_AUTH_ERROR, err.to_string())
    } else {
        Failure::from(err.to_string())
    }
}

fn on_vertex(
    args: &HarnessCommonArgs,
    settings: EffectiveSettings,
    lane: Option<&ConfiguredLane>,
    key_lane: Option<&ConfiguredLane>,
    sa_lane: Option<&ConfiguredLane>,
    stand_in_key: Option<ConfiguredLane>,
    listens: &Listens,
) -> Result<Connection, Failure> {
    let on_notice = &listens.notice;
    let for_run = |source: Arc<eva_model_vertex::GcloudTokenSource>| match &listens.gcloud_run {
        Some(run) => run.source(&source),
        None => source,
    };
    let project = settings.vertex_project.value.clone().unwrap_or_default();
    let model = settings.vertex_model.value.clone().unwrap_or_default();
    let location = settings.vertex_location.value.clone();
    let thinking = settings.vertex_thinking_level.value;
    let mut config = VertexConfig::new(project.clone(), model.clone())
        .with_location(location.clone())
        .with_thinking_level(thinking);
    if let Some(secs) = lane.and_then(|l| l.reach.timeout_secs).filter(|&s| s > 0) {
        config = config.with_timeout(Duration::from_secs(secs));
    }
    let room = &settings.vertex_thinking_room_tokens;
    if room.source != ValueSource::Default {
        config = config
            .with_answer_budget_tokens(DEFAULT_ANSWER_BUDGET_TOKENS)
            .with_thinking_room_tokens(room.value);
    }
    let set = |text: Option<String>| text.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let elsewhere = set(args.server.clone()).or_else(|| set(env::var(VERTEX_BASE_URL_ENV).ok()));
    if let Some(url) = &elsewhere {
        config = config.with_base_url(url);
    }
    let mut uses_relay = false;
    let home = crate::base::home_dir();
    let (api_key, credentials_file, client) = if let Some(key_lane) = key_lane {
        let key = vertex_api_key_for(key_lane, &home)?;
        let client = VertexClient::new(config, Arc::new(ApiKeyTokenSource::new(&key).map_err(vertex_failure)?)).map_err(vertex_failure)?;
        (Some(key), None, client)
    } else if let Some(sa_path) = sa_lane.and_then(crate::lane_credentials_file) {
        let expanded = crate::lanes_cmd::prepare_google_file(crate::lanes_cmd::GoogleFileKind::ServiceAccount, sa_path, &home)
            .map_err(|why| Failure::new(EXIT_AUTH_ERROR, why))?
            .expanded;
        let client = VertexClient::new(config, for_run(eva_model_vertex::shared_gcloud_for_file(&expanded))).map_err(vertex_failure)?;
        (None, Some(expanded), client)
    } else {
        let client = match RelayKeyTokenSource::from_env().map_err(|e| e.to_string())? {
            Some(relay_key) => {
                uses_relay = true;
                VertexClient::new(config, Arc::new(relay_key))
            }
            None => {
                let source = eva_model_vertex::shared_gcloud();
                let client = VertexClient::new(config, for_run(source.clone()));
                // A run starts its turn immediately, after installing its signal handlers.
                if client.is_ok() && listens.gcloud_run.is_none() {
                    source.fetch_ahead();
                }
                client
            }
        }
        .map_err(vertex_failure)?;
        (None, None, client)
    };
    let google_key_fallback = if api_key.is_none() && credentials_file.is_none() && !uses_relay {
        stand_in_key.map(|key_lane| GoogleKeyFallback {
            key_lane,
            elsewhere: elsewhere.clone(),
            on_notice: Arc::clone(on_notice),
        })
    } else {
        None
    };
    let client = client.with_on_notice({
        let on_notice = Arc::clone(on_notice);
        move |notice| on_notice(notice)
    });
    // Without the project: a session file can be passed on, and the name belongs to an account.
    let mut keep = BTreeMap::from([
        ("location".to_string(), location.clone()),
        ("thinking".to_string(), thinking.as_api_str().unwrap_or("default").to_string()),
    ]);
    if api_key.is_some() {
        keep.insert("sign_in".to_string(), BY_KEY.to_string());
    } else if credentials_file.is_some() {
        keep.insert("sign_in".to_string(), BY_SERVICE_ACCOUNT.to_string());
    }
    if let Some(lane) = lane {
        keep.insert("lane".into(), lane.id.clone());
    }
    let region = location.trim();
    let place = if api_key.is_some() {
        if region.is_empty() || region == "global" {
            "Vertex AI (API key)".to_string()
        } else {
            format!("Vertex AI (API key, {region})")
        }
    } else if credentials_file.is_some() {
        if region.is_empty() || region == "global" {
            "Vertex AI (service account)".to_string()
        } else {
            format!("Vertex AI (service account, {region})")
        }
    } else if region.is_empty() || region == "global" {
        "Vertex AI".to_string()
    } else {
        format!("Vertex AI ({region})")
    };
    let kind = LaneKind::Vertex {
        project_id: project.clone(),
        location: location.clone(),
        model: model.clone(),
        fast_model: String::new(),
        api_key,
        credentials_file,
    };
    let target = Target::new(lane.map(|l| l.id.as_str()), kind, args.window)
        .policy(lane.and_then(|l| l.reach.policy.as_ref()))
        .timeout(lane.and_then(|l| l.reach.timeout_secs))
        .thinking(thinking.as_api_str().unwrap_or("").into())
        .at(elsewhere)
        .called(models::called(lane, &model));
    let effort = target.hosted_effort(&model);
    Ok(Connection {
        routes: Default::default(),
        preset_active: false,
        worker: None,
        client: Arc::new(client),
        fallback_client: std::sync::OnceLock::new(),
        google_key_fallback: std::sync::Mutex::new(google_key_fallback),
        provider: Provider::Vertex,
        place,
        target,
        found: Mutex::default(),
        thinking: Some(thinking.clamp_for(&model)),
        effort: Some(effort),
        model,
        settings,
        keep,
    })
}

fn resolve_endpoint_and_model(server_arg: Option<&str>, model_arg: Option<&str>, key_env: Option<&str>) -> Result<Server, Failure> {
    #[cfg(feature = "full")]
    let data_dir = eva_data_dir();
    let key_env = key_env.map(str::trim).filter(|s| !s.is_empty());
    let api_key = eva_router::own_key(key_env.unwrap_or(ENDPOINT_KEY_ENV))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let model_arg = model_arg.map(str::trim).filter(|m| !m.is_empty());

    if let Some(server) = server_arg {
        let server = server.trim().to_string();
        if server.is_empty() {
            return Err("Server address must not be empty.".to_string().into());
        }
        #[cfg(feature = "full")]
        let key = api_key.or_else(|| crate::serve_cmd::managed_server_key_for_url(&data_dir, &server));
        #[cfg(not(feature = "full"))]
        let key = api_key;
        if let Some(model) = model_arg {
            return Ok(Server { base: server, model: model.to_string(), key, key_env: key_env.map(str::to_owned) });
        }
        let ep = eva_endpoints::probe(&server, key.as_deref().unwrap_or("")).map_err(|e| e.to_string())?;
        let model = pick_first_model(&ep)?;
        return Ok(Server { base: ep.base, model, key, key_env: key_env.map(str::to_owned) });
    }

    #[cfg(feature = "full")]
    let mut scan = eva_endpoints::scan(None);
    #[cfg(feature = "full")]
    crate::serve_cmd::enrich_scan_with_managed_server(&data_dir, &mut scan);
    #[cfg(not(feature = "full"))]
    let scan = eva_endpoints::scan(None);
    if scan.endpoints.is_empty() {
        return Err(NO_SERVER_FOUND_MSG.to_string().into());
    }
    if scan.endpoints.len() > 1 {
        let mut msg = String::from(
            "More than one model server is running on this computer. Pick one with --server <address>:\n",
        );
        for ep in &scan.endpoints {
            let kind = if ep.label.is_empty() { ep.kind.as_str() } else { ep.label.as_str() };
            let models = format_models(&ep.models, ep.auth);
            msg.push_str(&format!("  {}  {}  models: {}\n", ep.base, kind, models));
        }
        return Err(msg.trim_end().to_string().into());
    }

    let ep = &scan.endpoints[0];
    #[cfg(feature = "full")]
    let key = api_key.or_else(|| crate::serve_cmd::managed_server_key_for_url(&data_dir, &ep.base));
    #[cfg(not(feature = "full"))]
    let key = api_key;
    let model = match model_arg {
        Some(m) => m.to_string(),
        None => pick_first_model(ep)?,
    };
    Ok(Server { base: ep.base.clone(), model, key, key_env: key_env.map(str::to_owned) })
}

fn pick_first_model(ep: &DescribedEndpoint) -> Result<String, Failure> {
    if let Some(first) = ep.models.first() {
        return Ok(first.id.clone());
    }
    Err(match ep.auth {
        AuthState::Required => Failure::new(EXIT_AUTH_ERROR, crate::base::SERVER_KEY_REQUIRED_MSG),
        AuthState::Rejected => Failure::new(
            EXIT_AUTH_ERROR,
            format!("The server at {} rejected {ENDPOINT_KEY_ENV}. Check the key and retry.", ep.base),
        ),
        AuthState::None | AuthState::Accepted => {
            format!("The server at {} did not list any models. Pass --model <name> to choose one.", ep.base).into()
        }
    })
}

pub(crate) const NO_SAVED_FOLDER_MESSAGE: &str =
    "This conversation has no saved folder. Pass --workspace <folder> to choose where to open it.";

fn shown_folder(folder: &Path) -> String {
    eva_tui::clean(&crate::front::resume_list::clean_short_folder(&folder.to_string_lossy())).replace('\n', " ")
}

pub(crate) fn missing_saved_folder_message(folder: &Path) -> String {
    let shown = shown_folder(folder);
    format!("This conversation belongs to '{shown}', which is no longer there. Pass --workspace <folder> to open it somewhere else.")
}

pub(crate) fn opening_in_line(folder: &Path) -> String {
    let shown = shown_folder(folder);
    format!("Opening in {shown}.")
}

/// Whether `session`'s recorded folder refers to the same directory as `folder`.
pub(crate) fn session_matches_folder(session: &Session, folder: &Path) -> bool {
    session
        .workspace()
        .filter(|w| !w.trim().is_empty())
        .is_some_and(|w| chats::same_folder(Path::new(&chats::clean_folder_str(w)), folder))
}

/// Whether `<data>/work-native/<id>.jsonl` and `<data>/sessions/<id>.jsonl` both exist as regular files.
fn has_duplicate_id_files(data: &Path, id: &str) -> bool {
    if !chats::is_safe_id(id) {
        return false;
    }
    let regular_in = |subdir: &str| {
        let dir = data.join(subdir);
        std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
            && std::fs::symlink_metadata(dir.join(format!("{id}.jsonl")))
                .is_ok_and(|m| m.file_type().is_file() && !m.file_type().is_symlink())
    };
    regular_in("work-native") && regular_in("sessions")
}

/// Resolve a `--session <query>` (full ID, stem, short prefix, or words of its name/title)
/// against local conversations in `data`. Refuses ambiguous matches and duplicate same-ID files.
pub(crate) fn resolve_session_query(data: &Path, query: &str) -> Result<String, Refused> {
    let query = query.trim();
    let shown = || eva_tui::clean(query).replace('\n', " ");
    let all = chats::all(data);
    let resolved = match chats::resolve(&all, |g| g.id.as_str(), |g| g.title.clone().unwrap_or_default(), query) {
        chats::Match::One(i) => all[i].id.clone(),
        chats::Match::Many(hits) => {
            let first_id = &all[hits[0]].id;
            if hits.iter().all(|&i| all[i].id == *first_id) {
                return Err(Refused::Failed(format!(
                    "More than one saved conversation has the ID `{first_id}`. Remove or rename one copy before resuming."
                )));
            }
            let all_ids: Vec<&str> = all.iter().map(|g| g.id.as_str()).collect();
            let names: Vec<String> = hits
                .iter()
                .take(5)
                .map(|&i| chats::short_id(&all[i].id, all_ids.iter().copied()))
                .collect();
            return Err(Refused::Failed(format!(
                "More than one conversation matches `{}` ({}). Write more of the ID.",
                shown(),
                names.join(", ")
            )));
        }
        chats::Match::None => {
            if has_duplicate_id_files(data, query) {
                return Err(Refused::Failed(format!(
                    "More than one saved conversation has the ID `{query}`. Remove or rename one copy before resuming."
                )));
            }
            if chats::file_of(data, query).is_none() {
                return Err(Refused::Failed(format!("No conversation matches `{}`.", shown())));
            }
            query.to_string()
        }
    };
    if has_duplicate_id_files(data, &resolved) {
        return Err(Refused::Failed(format!(
            "More than one saved conversation has the ID `{resolved}`. Remove or rename one copy before resuming."
        )));
    }
    Ok(resolved)
}

fn workspace_of_saved(saved_folder: Option<&str>) -> Result<Workspace, Refused> {
    let Some(raw) = saved_folder.filter(|w| !w.trim().is_empty()) else {
        return Err(Refused::Failed(NO_SAVED_FOLDER_MESSAGE.into()));
    };
    let clean = PathBuf::from(chats::clean_folder_str(raw));
    if !clean.is_dir() {
        return Err(Refused::Failed(missing_saved_folder_message(&clean)));
    }
    Workspace::new(&clean).map_err(|_| Refused::Failed(missing_saved_folder_message(&clean)))
}

/// Canonical session ID and workspace resolved without taking the session lock (for interactive TUI
/// and background handoff pre-checks).
pub(crate) struct NamedTarget {
    pub(crate) id: String,
    pub(crate) workspace: Workspace,
    pub(crate) moved_from_caller: bool,
}

/// Resolve a `--session <query>` and its target workspace without acquiring the session lock.
pub(crate) fn resolve_named_session_target(
    data: &Path,
    args: &HarnessCommonArgs,
    caller: &Path,
    query: &str,
) -> Result<NamedTarget, Refused> {
    let id = resolve_session_query(data, query)?;
    let file = chats::file_of(data, &id)
        .ok_or_else(|| Refused::Failed(format!("No conversation matches `{}`.", query.trim())))?;
    let saved_folder = eva_harness::glance(&file)
        .and_then(|g| g.workspace)
        .or_else(|| chats::read(data, &id).ok().and_then(|s| s.workspace().map(str::to_string)));
    let (workspace, moved_from_caller) = match args.workspace.as_deref() {
        Some(explicit) => (
            Workspace::new(caller.join(explicit)).map_err(|e| Refused::Failed(e.to_string()))?,
            false,
        ),
        None => {
            let ws = workspace_of_saved(saved_folder.as_deref())?;
            let moved = !chats::same_folder(ws.root(), caller);
            (ws, moved)
        }
    };
    Ok(NamedTarget { id, workspace, moved_from_caller })
}

/// Session and workspace resolved upfront before trusting a folder, applying permissions, choosing a
/// model, or exposing tools.
pub(crate) struct ResolvedStart {
    pub(crate) saved: SavedChat,
    pub(crate) workspace: Workspace,
    pub(crate) moved_from_caller: bool,
    pub(crate) same_session_folder: bool,
}

/// Resolve the session and effective workspace for `eva run` / plain `eva chat --local`.
pub(crate) fn resolve_start_in(
    data: PathBuf,
    args: &HarnessCommonArgs,
    caller: &Path,
    opened: Opened,
) -> Result<ResolvedStart, Refused> {
    if let Some(query) = args.session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let id = resolve_session_query(&data, query)?;
        let (session, held) = chats::open(&data, &id, WHO)?;
        let (workspace, moved_from_caller, same_session_folder) = match args.workspace.as_deref() {
            Some(explicit) => {
                let ws = Workspace::new(caller.join(explicit))
                    .map_err(|e| Refused::Failed(e.to_string()))?
                    .with_opened(opened);
                let same = session_matches_folder(&session, ws.root());
                (ws, false, same)
            }
            None => {
                let ws = workspace_of_saved(session.workspace())?.with_opened(opened);
                let moved = !chats::same_folder(ws.root(), caller);
                (ws, moved, true)
            }
        };
        crate::front::going_on::mark_looked_at(&data, session.id());
        let saved = SavedChat {
            data,
            workspace: workspace.root().to_string_lossy().into_owned(),
            session: Some((session, held)),
            notes: Vec::new(),
        };
        return Ok(ResolvedStart { saved, workspace, moved_from_caller, same_session_folder });
    }
    let workspace = match args.workspace.as_deref() {
        Some(explicit) => Workspace::new(caller.join(explicit)),
        None => Workspace::new(caller),
    }
    .map_err(|e| Refused::Failed(e.to_string()))?
    .with_opened(opened);
    let saved = SavedChat::named_in(data, args, workspace.root())?;
    let same_session_folder = saved.current().is_some();
    Ok(ResolvedStart { saved, workspace, moved_from_caller: false, same_session_folder })
}

/// Where a chat is saved. The file is made for the first message, so that a chat that is left
/// right away leaves nothing behind.
pub(crate) struct SavedChat {
    data: PathBuf,
    workspace: String,
    session: Option<(Session, Held)>,
    /// Notes for the start of the file.
    pub(crate) notes: Vec<String>,
}

impl SavedChat {
    /// A new chat in this folder.
    pub(crate) fn new(workspace: &Path) -> Self {
        Self {
            data: eva_data_dir(),
            workspace: workspace.to_string_lossy().into_owned(),
            session: None,
            notes: Vec::new(),
        }
    }

    /// The chat that `--session` or `--continue` names, or a new one.
    pub(crate) fn named_in(data: PathBuf, args: &HarnessCommonArgs, workspace: &Path) -> Result<Self, Refused> {
        let mut chat = Self {
            data,
            workspace: workspace.to_string_lossy().into_owned(),
            session: None,
            notes: Vec::new(),
        };
        let id = match args.session.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(query) => Some(resolve_session_query(&chat.data, query)?),
            None if args.continue_session => {
                let latest = chats::all(&chat.data).into_iter().find(chats::of_folder(workspace));
                let none = || Refused::Failed(format!("No previous session found for workspace '{}'.", workspace.display()));
                let id = latest.ok_or_else(none)?.id;
                if has_duplicate_id_files(&chat.data, &id) {
                    return Err(Refused::Failed(format!(
                        "More than one saved conversation has the ID `{id}`. Remove or rename one copy before resuming."
                    )));
                }
                Some(id)
            }
            None => None,
        };
        chat.session = id.map(|id| chats::open(&chat.data, &id, WHO)).transpose()?;
        if let Some((session, _)) = &chat.session {
            crate::front::going_on::mark_looked_at(&chat.data, session.id());
        }
        Ok(chat)
    }

    pub(crate) fn current(&self) -> Option<&Session> {
        self.session.as_ref().map(|(session, _)| session)
    }

    pub(crate) fn current_mut(&mut self) -> Option<&mut Session> {
        self.session.as_mut().map(|(session, _)| session)
    }

    pub(crate) fn replace(&mut self, session: Option<(Session, Held)>) {
        self.session = session;
    }

    /// Record a model choice in an already open chat without creating a file for an empty one.
    pub(crate) fn record_model(&mut self, model: String, settings: BTreeMap<String, String>) -> Result<(), String> {
        let Some((session, _)) = &mut self.session else { return Ok(()) };
        if session.model() != Some(&model) || session.settings() != &settings {
            session.use_model(model, settings).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Record a reached model in an already open chat.
    pub(crate) fn record_connection(&mut self, with: &Connection) -> Result<(), String> {
        let model = encode_session_model(with.provider, &with.model);
        self.record_model(model, with.keep.clone())
    }

    /// Remove a newly created chat that failed before its first step.
    pub(crate) fn discard(&mut self) {
        let Some((session, held)) = self.session.take() else { return };
        let path = session.path().to_path_buf();
        let lock = path.with_extension("lock");
        let outputs = session.sent_folder().parent().map(Path::to_path_buf);
        drop((session, held));
        for sidecar in ["goal", "asks", "used", "program"] {
            let _ = eva_harness::delete_beside(&path, sidecar);
        }
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&lock);
        if let Some(outputs) = outputs {
            let _ = std::fs::remove_dir_all(outputs);
        }
    }

    /// The file to write to, made now if it is not there yet.
    pub(crate) fn open(&mut self, with: &Connection) -> Result<&mut Session, String> {
        let kept = match self.session.take() {
            Some(kept) => kept,
            None => chats::create(&self.data, &self.workspace, WHO)?,
        };
        let (session, _) = self.session.insert(kept);
        let model = encode_session_model(with.provider, &with.model);
        if session.model() != Some(&model) || session.settings() != &with.keep {
            session.use_model(model, with.keep.clone()).map_err(|e| e.to_string())?;
        }
        for note in &self.notes {
            let there = session.events().iter()
                .any(|ev| matches!(ev, HarnessEvent::Warning { message } if message == note));
            if !there {
                session
                    .append_event(HarnessEvent::Warning { message: note.clone() })
                    .map_err(|e| format!("Could not record starter kits in session: {e}"))?;
            }
        }
        Ok(session)
    }

    /// The file to write to for a vendor program turn, created on first message just like [`open`].
    pub(crate) fn open_program(&mut self, chosen: &crate::front::models::Chosen) -> Result<&mut Session, String> {
        let kept = match self.session.take() {
            Some(kept) => kept,
            None => chats::create(&self.data, &self.workspace, WHO)?,
        };
        let (session, _) = self.session.insert(kept);
        let (model, settings) = crate::front::programs::session_header(chosen);
        if session.model() != Some(&model) || session.settings() != &settings {
            session.use_model(model, settings).map_err(|e| e.to_string())?;
        }
        Ok(session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LaneReach;
    use eva_doctor::LaneKeySpec;

    #[test]
    fn a_pin_never_picks_the_first_of_two_accounts_with_the_same_id_or_label() {
        let mut local = openai_lane("my-lane");
        let mut hosted = bare_vertex("my-lane", "demo");
        assert!(find_lane(&[local.clone(), hosted.clone()], "my-lane").is_err());
        hosted.id = "hosted".into();
        local.label = "shared name".into();
        hosted.label = "Shared Name".into();
        let lanes = [local, hosted];
        assert!(find_lane(&lanes, "shared name").is_err());
        assert_eq!(find_lane(&lanes, "my-lane").unwrap().kind, "openai");
    }

    #[test]
    fn a_legacy_local_choice_does_not_replace_a_saved_fallback() {
        let data = tempfile::tempdir().unwrap();
        let config = "[models.tier4_fedora_local]\nenabled = true\nmodel = \"demo\"\nbase_url = \"http://127.0.0.1:9/v1\"";
        std::fs::write(data.path().join("eva.toml"), config).unwrap();
        let (mut lanes, count) = load_resume_lanes(data.path()).unwrap();
        let local = find_lane(&lanes, "tier4_fedora_local").unwrap();
        assert!(matches!(lane_key(local), Ok(None)));
        assert!(automatic_lanes(&lanes, count).next().is_none());
        lanes.push(openai_lane("saved"));
        assert_eq!(automatic_lanes(&lanes, count).next().unwrap().id, "saved");
        let mut colliding = bare_vertex("other", "demo");
        colliding.label = "tier4_fedora_local".into();
        lanes.insert(0, colliding);
        assert!(find_lane(&lanes, "tier4_fedora_local").unwrap().reach.legacy_local);
    }

    fn bare_vertex(id: &str, model: &str) -> ConfiguredLane {
        ConfiguredLane {
            id: id.into(),
            label: id.into(),
            kind: "vertex".into(),
            key_spec: None,
            reach: LaneReach {
                project_id: "demo-project".into(),
                location: "global".into(),
                model: model.into(),
                ..LaneReach::default()
            },
        }
    }

    fn saved_models_key(id: &str, model: &str) -> ConfiguredLane {
        ConfiguredLane {
            id: id.into(),
            label: model.into(),
            kind: "vertex".into(),
            key_spec: Some(LaneKeySpec {
                lane_id: id.into(),
                label: model.into(),
                source: LaneKeySource::Vault("vertex:api-key:demo".into()),
            }),
            reach: LaneReach {
                location: "global".into(),
                model: model.into(),
                ..LaneReach::default()
            },
        }
    }

    fn sa_vertex(id: &str, model: &str) -> ConfiguredLane {
        ConfiguredLane {
            id: id.into(),
            label: id.into(),
            kind: "vertex".into(),
            key_spec: Some(LaneKeySpec {
                lane_id: id.into(),
                label: id.into(),
                source: LaneKeySource::CredentialsFile("~/sa.json".into()),
            }),
            reach: LaneReach {
                project_id: "demo-sa-proj".into(),
                location: "global".into(),
                model: model.into(),
                ..LaneReach::default()
            },
        }
    }

    fn openai_lane(id: &str) -> ConfiguredLane {
        ConfiguredLane {
            id: id.into(),
            label: id.into(),
            kind: "openai".into(),
            key_spec: None,
            reach: LaneReach {
                base_url: "http://127.0.0.1:8080/v1".into(),
                model: "local-model".into(),
                ..LaneReach::default()
            },
        }
    }

    #[test]
    fn live_saved_models_key_beats_bare_vertex_lane_without_disturbing_other_providers_or_preferences() {
        let bare = bare_vertex("adc-file", "gemini-4-carbon");
        let saved_key = saved_models_key("adc_1", "gemini-4-neon");
        let sa = sa_vertex("sa-file", "gemini-4-neon");
        let local = openai_lane("local-1");

        // 1. Bare Vertex lane in eva.toml + live saved Models key -> saved key wins in both default and Vertex selection.
        let file = [bare.clone()];
        let saved = [saved_key.clone()];
        assert_eq!(promote_live_saved_google_key(&file[0], &saved, false, &|_| true).id, "adc_1");
        assert_eq!(select_default_vertex_lane(&file, &saved, false, &|_| true).unwrap().id, "adc_1");

        // 2. Dead/missing saved Models key -> stays on bare Vertex lane instead of failing auth.
        assert_eq!(promote_live_saved_google_key(&file[0], &saved, false, &|_| false).id, "adc-file");
        assert_eq!(select_default_vertex_lane(&file, &saved, false, &|_| false).unwrap().id, "adc-file");

        // 3. Explicit --project (`project_asked == true`) -> keeps bare Vertex sign-in, never switches to API key.
        assert_eq!(promote_live_saved_google_key(&file[0], &saved, true, &|_| true).id, "adc-file");
        assert_eq!(select_default_vertex_lane(&file, &saved, true, &|_| true).unwrap().id, "adc-file");

        // 4. Service account or key lane already in eva.toml wins over saved Models key without opening vault.
        let file_with_sa = [sa.clone(), bare.clone()];
        assert_eq!(promote_live_saved_google_key(&file_with_sa[0], &saved, false, &|_| unreachable!()).id, "sa-file");
        assert_eq!(select_default_vertex_lane(&file_with_sa, &saved, false, &|_| unreachable!()).unwrap().id, "sa-file");

        // 5. Non-Vertex lane ahead of bare Vertex stays ahead (other providers untouched).
        let file_with_local = [local.clone(), bare.clone()];
        assert_eq!(promote_live_saved_google_key(&file_with_local[0], &saved, false, &|_| true).id, "local-1");

        // 6. Explicit model preference in settings.toml (SettingsFile) or CLI flag is preserved on default selection,
        // while API key own_place still overrides Google Cloud project/location.
        let mut settings = load_settings(&SettingsOverrides::default()).unwrap();
        settings.vertex_project.value = Some("demo-project".into());
        settings.vertex_project.source = ValueSource::SettingsFile;
        settings.vertex_location.value = "europe-west4".into();
        settings.vertex_location.source = ValueSource::SettingsFile;
        settings.vertex_model.value = Some("gemini-4-carbon".into());
        settings.vertex_model.source = ValueSource::SettingsFile;
        fill_from_lane(&mut settings, &saved_key, false, true).unwrap();
        assert_eq!(settings.vertex_model.value.as_deref(), Some("gemini-4-carbon"));
        assert_eq!(settings.vertex_project.value, None);
        assert_eq!(settings.vertex_location.value, "global");
    }

    #[test]
    fn project_asked_never_selects_service_account_or_api_key_lane() {
        let bare = bare_vertex("adc-file", "gemini-4-carbon");
        let sa = sa_vertex("sa-file", "gemini-4-neon");
        let saved_key = saved_models_key("adc_1", "gemini-4-neon");

        // With --project (project_asked == true), neither service account nor API key is selected.
        assert_eq!(
            select_default_vertex_lane(&[sa.clone(), bare.clone()], &[saved_key.clone()], true, &|_| true)
                .map(|l| l.id.as_str()),
            Some("adc-file")
        );
        assert!(
            select_default_vertex_lane(&[sa.clone()], &[saved_key], true, &|_| true).is_none(),
            "service account must not be selected when an explicit project was requested"
        );
    }

    #[test]
    fn saved_vertex_lane_guard_blocks_removed_or_retyped_service_account_and_keeps_old_compatible_chats() {
        let sa = sa_vertex("sa-lane", "gemini-4-neon");
        let key = saved_models_key("sa-lane", "gemini-4-neon");
        let bare = bare_vertex("sa-lane", "gemini-4-neon");
        let local = openai_lane("sa-lane");

        // Valid saved service-account chat passes when lane is still a Vertex service account.
        assert_eq!(
            saved_vertex_lane_error(Some(Provider::Vertex), Some(BY_SERVICE_ACCOUNT), Some("sa-lane"), Some(&sa)),
            None
        );
        // Disappeared, retyped to API key, retyped to personal sign-in, or retyped to OpenAI -> refused.
        for changed in [None, Some(&key), Some(&bare), Some(&local)] {
            let err = saved_vertex_lane_error(
                Some(Provider::Vertex),
                Some(BY_SERVICE_ACCOUNT),
                Some("sa-lane"),
                changed,
            )
            .expect("missing or changed service-account lane must be refused");
            assert!(err.contains("sa-lane") && err.contains("--lane"), "{err}");
            assert!(!err.contains("sa.json") && !err.contains("demo-sa-proj"), "{err}");
        }
        // Saved API-key chat retyped to service account or OpenAI -> refused.
        for changed in [None, Some(&sa), Some(&bare), Some(&local)] {
            assert!(saved_vertex_lane_error(Some(Provider::Vertex), Some(BY_KEY), Some("sa-lane"), changed).is_some());
        }
        // Old saved Vertex chat with explicit lane (no sign_in field) still works if lane exists,
        // and refuses instead of falling back if its explicit lane disappeared.
        assert_eq!(
            saved_vertex_lane_error(Some(Provider::Vertex), None, Some("sa-lane"), Some(&sa)),
            None
        );
        assert!(saved_vertex_lane_error(Some(Provider::Vertex), None, Some("sa-lane"), None).is_some());
        // Old saved Vertex chat without explicit lane stays compatible.
        assert_eq!(saved_vertex_lane_error(Some(Provider::Vertex), None, None, None), None);
        // Non-Vertex providers are untouched.
        assert_eq!(saved_vertex_lane_error(Some(Provider::Local), None, Some("gone"), None), None);
    }

    #[test]
    fn vertex_api_key_for_keeps_file_backed_keys_unread_and_rejects_service_account_json() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let key_path = home.join("demo-vertex.key");
        let secret = "made-up-file-backed-key-111";
        std::fs::write(&key_path, format!("{secret}\n")).unwrap();

        let key_lane = ConfiguredLane {
            id: "v-file".into(),
            label: "v-file".into(),
            kind: "vertex".into(),
            key_spec: Some(LaneKeySpec {
                lane_id: "v-file".into(),
                label: "v-file".into(),
                source: LaneKeySource::KeyFile("~/demo-vertex.key".into()),
            }),
            reach: LaneReach {
                location: "global".into(),
                model: "gemini-4-neon".into(),
                ..LaneReach::default()
            },
        };
        let key = vertex_api_key_for(&key_lane, &home).unwrap_or_else(|_| panic!("file key should resolve"));
        assert_eq!(key.file_path(), Some(key_path.as_path()), "file-backed key must remain ApiKey::from_file");
        assert_eq!(key.expose(), "", "file-backed key must not be materialized into ApiKey::Value");
        let dbg = format!("{key:?}");
        assert!(!dbg.contains(secret) && !dbg.contains("demo-vertex.key"), "{dbg}");

        // Rotating or deleting the key file takes effect on the next read().
        let rotated = "made-up-file-backed-key-222";
        std::fs::write(&key_path, format!("{rotated}\n")).unwrap();
        assert_eq!(key.read().unwrap(), rotated);
        std::fs::remove_file(&key_path).unwrap();
        assert!(key.read().is_err());

        // Service account lane and SA JSON placed in api_key_file are always refused as API keys.
        let sa_path = home.join("demo-sa.json");
        std::fs::write(
            &sa_path,
            r#"{"type":"service_account","project_id":"demo-sa-proj","private_key":"made-up"}"#,
        )
        .unwrap();
        let sa = sa_vertex("sa-lane", "gemini-4-neon");
        assert!(vertex_api_key_for(&sa, &home).is_err());

        let bad_key_lane = ConfiguredLane {
            key_spec: Some(LaneKeySpec {
                lane_id: "v-bad".into(),
                label: "v-bad".into(),
                source: LaneKeySource::KeyFile("~/demo-sa.json".into()),
            }),
            ..key_lane
        };
        let err = vertex_api_key_for(&bad_key_lane, &home).unwrap_err();
        assert!(err.message.contains("Service account") && !err.message.contains("demo-sa.json") && !err.message.contains("demo-sa-proj"), "{}", err.message);
    }
}
