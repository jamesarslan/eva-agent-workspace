//! Categorized model, subscription, and active-route catalog shared by
//! `/api/local/model-connections`, `/api/local/model-router`, and `/api/local/presets`.
//!
//! Security contract (AGENTS.md Rule 3):
//! - Never reads, opens, copies, or proxies vendor credential files.
//! - Passive inspection uses only cached binary/model probes, secret-free config metadata,
//!   and saved database records.
//! - Never includes raw URLs, host addresses, vault slots, or credential strings in output.

use std::collections::{HashMap, HashSet};

use eva_local::presets::{OmpAvailableModel, OmpCapabilities};
use serde::Serialize;
use serde_json::{json, Value};

use crate::config::{ChatEngine, EvaConfig};
use crate::db::EvaDb;
use crate::local::{is_free_model, shared_provider_preset_id, SharedProviderRecord};
use crate::server_effort;

pub(crate) const CATEGORY_SUBSCRIPTION: &str = "subscription";
pub(crate) const CATEGORY_FEDERATED: &str = "federated_api";
pub(crate) const CATEGORY_CLOUD: &str = "cloud";
pub(crate) const CATEGORY_LOCAL: &str = "local";

pub(crate) const AUTH_EXISTING_SUBSCRIPTION: &str = "existing_subscription";
pub(crate) const AUTH_LINKED_PROFILE: &str = "linked_profile";
pub(crate) const AUTH_FEDERATED_OAUTH: &str = "federated_oauth";
pub(crate) const AUTH_API_ACCOUNT: &str = "api_account";
pub(crate) const AUTH_GOOGLE_ADC: &str = "google_adc";
pub(crate) const AUTH_LOCAL_SERVER: &str = "local_server";

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ActiveChatSummary {
    pub engine: String,
    pub engine_label: String,
    pub category: String,
    pub category_label: String,
    pub provider: String,
    pub provider_label: String,
    pub model: String,
    pub model_label: String,
    pub thinking_level: String,
    pub account_id: String,
    pub preset: String,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ActiveWorkSummary {
    pub harness: String,
    pub harness_label: String,
    pub category: String,
    pub category_label: String,
    pub provider: String,
    pub provider_label: String,
    pub model: String,
    pub model_label: String,
    pub thinking_level: String,
    pub account_id: String,
    pub preset: String,
    pub ready: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct FallbackLaneSummary {
    pub id: String,
    pub label: String,
    pub category: String,
    pub provider: String,
    pub model: String,
    pub thinking_level: String,
    pub on: bool,
    pub ready: bool,
    pub is_first: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ActiveSummary {
    pub chat: ActiveChatSummary,
    pub work: ActiveWorkSummary,
    pub fallback_order: Vec<FallbackLaneSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CatalogItem {
    pub id: String,
    pub kind: String,
    pub category: String,
    pub category_label: String,
    pub group_label: String,
    pub auth_source: String,
    pub is_default: bool,
    pub is_chat_default: bool,
    pub is_work_default: bool,
    pub engine: String,
    pub provider: String,
    pub provider_label: String,
    pub model: String,
    pub model_label: String,
    pub selector: String,
    pub connection_id: String,
    pub account_id: String,
    pub thinking_levels: Vec<String>,
    pub default_thinking: String,
    pub reasoning: bool,
    pub ready: bool,
    pub can_use_in_chat: bool,
    pub can_use_in_work: bool,
    pub can_change_model: bool,
    pub free_only: bool,
    pub detail: String,
}

pub(crate) struct CatalogBundle {
    pub active_summary: ActiveSummary,
    /// The model of the settings file that answers a chat of Eva Native without a choice of its own,
    /// also while new chats start with something else.
    pub native_first: Option<String>,
    pub catalog: Vec<CatalogItem>,
    pub omp_models: Vec<OmpAvailableModel>,
    pub omp_presets: Vec<Value>,
    pub omp_default_model: Option<String>,
    pub omp_default_thinking: Option<String>,
}

pub(crate) struct CatalogInput<'a> {
    pub cfg: &'a EvaConfig,
    pub db: Option<&'a EvaDb>,
    pub shared_providers: &'a [SharedProviderRecord],
    pub managed_connections: &'a [(String, String, bool)],
    pub vendor_profiles: &'a [Value],
    pub default_harnesses: &'a Value,
    pub sign_in_options: &'a Value,
    pub omp_caps: &'a OmpCapabilities,
    /// OMP is installed, but its models have not been read yet.
    pub omp_pending: bool,
    pub omp_work_preset: &'a str,
    pub unavailable_ids: &'a HashSet<String>,
    pub lane_reachability: Option<&'a HashMap<String, bool>>,
    pub freehand_turbo: bool,
}

/// Keep saved presets visible even before OMP is installed. Probing a binary
/// determines availability, while the profile supplies the names and models.
pub(crate) fn omp_catalog(
    bin: Option<&std::path::Path>,
    config: Option<&std::path::Path>,
    fresh: bool,
) -> OmpCapabilities {
    match bin {
        Some(_) => eva_local::presets::probe_omp_capabilities_cached(bin, config, fresh),
        None => eva_local::presets::probe_omp_capabilities(None, config),
    }
}

/// Whether OMP can answer. It lists only models it has a sign-in or key for and starts with one
/// of them by itself, except the Mac's built-in model, which has to be chosen.
pub(crate) fn omp_usable(caps: &OmpCapabilities) -> bool {
    caps.models.iter().any(|m| m.provider != "apple")
        || caps.default_model.as_deref().is_some_and(|m| eva_local::presets::omp_model(m, &caps.models).is_some())
        || caps.presets.iter().any(|p| caps.preset_model(p).is_ok())
}

pub(crate) fn engine_label(engine: &str) -> &'static str {
    match engine {
        "harness" | "eva" => "Eva Native",
        "classic" => "Eva Classic",
        "omp" => "OMP",
        "claude" => "Claude Code",
        "codex" => "Codex CLI",
        "freehand" => "FreeHand",
        "pi" => "Pi",
        "agy" => "Antigravity",
        other => eva_acp::Program::parse(other).map_or("Agent", eva_acp::Program::label),
    }
}

pub(crate) fn format_provider_label(raw: &str) -> String {
    let key = raw.trim().to_ascii_lowercase();
    match key.as_str() {
        "google-vertex" | "vertex" => "Google Vertex".into(),
        "google" => "Google".into(),
        "anthropic" => "Anthropic".into(),
        "openai-codex" => "OpenAI Codex".into(),
        "openai" => "OpenAI".into(),
        "openrouter" => "OpenRouter".into(),
        "deepseek" => "DeepSeek".into(),
        "xai" => "xAI".into(),
        "github-copilot" => "GitHub Copilot".into(),
        "ollama" => "Ollama".into(),
        "lm-studio" | "lmstudio" => "LM Studio".into(),
        "llama.cpp" | "llamacpp" => "llama.cpp".into(),
        "claude" => "Claude Code".into(),
        "codex" => "Codex CLI".into(),
        "freehand" => "FreeHand".into(),
        "pi" => "Pi".into(),
        "" => "Provider".into(),
        _ if eva_acp::Program::parse(&key).is_some() => engine_label(&key).into(),
        _ => key
            .split(['-', '_'])
            .filter(|part| !part.is_empty())
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Whether OMP uses this name for a server that a person runs. It does not say where that server is,
/// so nothing may be called local or free because of it.
pub(crate) fn is_own_omp_server(provider: &str) -> bool {
    let key = provider.trim().to_ascii_lowercase();
    matches!(key.as_str(), "ollama" | "lm-studio" | "lmstudio" | "llama.cpp" | "llamacpp" | "vllm" | "local")
        || key.starts_with("local-")
        || key.starts_with("local_")
}

pub(crate) fn classify_omp_provider(provider: &str) -> (&'static str, &'static str, &'static str) {
    let key = provider.trim().to_ascii_lowercase();
    if matches!(
        key.as_str(),
        "openai-codex" | "anthropic" | "github-copilot" | "claude" | "codex"
    ) {
        (
            CATEGORY_SUBSCRIPTION,
            "Subscription",
            AUTH_EXISTING_SUBSCRIPTION,
        )
    } else if matches!(key.as_str(), "google-vertex" | "vertex") {
        (CATEGORY_CLOUD, "Vertex AI", AUTH_GOOGLE_ADC)
    } else if key == "openrouter" {
        (CATEGORY_FEDERATED, "OpenRouter", AUTH_EXISTING_SUBSCRIPTION)
    } else if is_own_omp_server(provider) {
        (CATEGORY_CLOUD, "Set up in OMP", AUTH_LOCAL_SERVER)
    } else {
        (CATEGORY_CLOUD, "Cloud", AUTH_EXISTING_SUBSCRIPTION)
    }
}

pub(crate) fn classify_shared_provider(
    rec: &SharedProviderRecord,
) -> (&'static str, &'static str, &'static str) {
    if rec.provider == "openrouter" {
        (CATEGORY_FEDERATED, "OpenRouter", AUTH_FEDERATED_OAUTH)
    } else if rec.local_server() {
        (CATEGORY_LOCAL, "Local", AUTH_LOCAL_SERVER)
    } else {
        (CATEGORY_CLOUD, rec.provider_name(), AUTH_API_ACCOUNT)
    }
}

/// The levels a message to this account can ask for. A person's own server that does not say what it
/// takes gets only the level saved with the account.
pub(crate) fn shared_provider_thinking_levels(rec: &SharedProviderRecord) -> Vec<String> {
    let base = rec.api_base();
    if rec.on_own_server() {
        owned(&server_effort::choices(&base, &rec.model))
    } else {
        owned(&eva_turns::service_levels(&base, &rec.model))
    }
}

/// The level of a message that asks for none. Empty when the model uses its own.
pub(crate) fn shared_provider_default_thinking(rec: &SharedProviderRecord) -> String {
    if rec.on_own_server() {
        server_effort::usual(&rec.api_base(), &rec.model, rec.lane_effort())
    } else if rec.lane_effort().is_empty() {
        eva_turns::preferred_effort(&shared_provider_thinking_levels(rec)).into()
    } else {
        rec.sent_effort().unwrap_or_default()
    }
}

fn owned(levels: &[&str]) -> Vec<String> {
    levels.iter().map(|level| level.to_string()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AddressPlace {
    /// Loopback on this computer (localhost, *.localhost, 127.0.0.0/8, ::1).
    ThisComputer,
    /// Home or private network: RFC1918, link-local, 100.64.0.0/10 as VPNs use it, ULA and
    /// link-local IPv6, *.local and *.internal. Another name can lead anywhere, so it is remote.
    HomeNetwork,
    /// Any other address, or unparseable URL.
    Remote,
}

impl AddressPlace {
    pub(crate) fn is_local(self) -> bool {
        matches!(self, Self::ThisComputer | Self::HomeNetwork)
    }

    pub(crate) fn is_this_computer(self) -> bool {
        self == Self::ThisComputer
    }
}

fn ipv4_place(v4: std::net::Ipv4Addr) -> AddressPlace {
    let [a, b, ..] = v4.octets();
    if v4.is_loopback() {
        AddressPlace::ThisComputer
    } else if v4.is_private() || v4.is_link_local() || (a == 100 && (b & 0xc0) == 64) {
        AddressPlace::HomeNetwork
    } else {
        AddressPlace::Remote
    }
}

/// Where a model server URL lives: loopback on this computer, the home network, or remote.
pub(crate) fn address_place(base_url: &str) -> AddressPlace {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return AddressPlace::Remote;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return AddressPlace::Remote;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return AddressPlace::Remote;
    }
    match parsed.host() {
        Some(url::Host::Ipv4(v4)) => ipv4_place(v4),
        Some(url::Host::Ipv6(v6)) => {
            if v6.is_loopback() {
                AddressPlace::ThisComputer
            } else if let Some(v4) = v6.to_ipv4_mapped() {
                ipv4_place(v4)
            } else {
                let first = v6.segments()[0];
                if (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80 {
                    AddressPlace::HomeNetwork
                } else {
                    AddressPlace::Remote
                }
            }
        }
        Some(url::Host::Domain(domain)) => {
            let host = domain.strip_suffix('.').unwrap_or(domain).to_ascii_lowercase();
            if host.is_empty() || host.starts_with('.') || host.contains("..") {
                return AddressPlace::Remote;
            }
            if host == "localhost" || host.ends_with(".localhost") {
                AddressPlace::ThisComputer
            } else if [".local", ".internal"].iter().any(|suffix| host.ends_with(suffix)) {
                AddressPlace::HomeNetwork
            } else {
                AddressPlace::Remote
            }
        }
        None => AddressPlace::Remote,
    }
}

pub(crate) fn classify_lane(
    lane: &eva_router::Lane,
) -> (&'static str, &'static str, &'static str, &'static str, String) {
    match &lane.kind {
        kind @ eva_router::LaneKind::Vertex { model, .. } => (
            CATEGORY_CLOUD,
            "Vertex AI",
            if kind.has_google_key() { AUTH_API_ACCOUNT } else { AUTH_GOOGLE_ADC },
            "Google Vertex",
            model.clone(),
        ),
        eva_router::LaneKind::OpenAi {
            base_url, model, ..
        } => {
            if address_place(base_url).is_local() {
                (
                    CATEGORY_LOCAL,
                    "Local",
                    AUTH_LOCAL_SERVER,
                    "Local server",
                    model.clone(),
                )
            } else if base_url.to_ascii_lowercase().contains("openrouter.ai") {
                (
                    CATEGORY_FEDERATED,
                    "OpenRouter",
                    AUTH_API_ACCOUNT,
                    "OpenRouter",
                    model.clone(),
                )
            } else {
                (
                    CATEGORY_CLOUD,
                    "Cloud",
                    AUTH_API_ACCOUNT,
                    eva_router::service_name(base_url).unwrap_or("OpenAI-compatible"),
                    model.clone(),
                )
            }
        }
        eva_router::LaneKind::Codex { model, .. } => (
            CATEGORY_SUBSCRIPTION,
            "Subscription",
            AUTH_EXISTING_SUBSCRIPTION,
            "ChatGPT sign-in",
            model.clone(),
        ),
        eva_router::LaneKind::ChatGpt { model, .. } => (
            CATEGORY_SUBSCRIPTION,
            "Subscription",
            AUTH_EXISTING_SUBSCRIPTION,
            "ChatGPT, Eva's own sign-in",
            model.clone(),
        ),
        eva_router::LaneKind::Cli { .. } => (
            CATEGORY_SUBSCRIPTION,
            "Subscription",
            AUTH_EXISTING_SUBSCRIPTION,
            "CLI lane",
            "Command-line tool".into(),
        ),
    }
}

pub(crate) fn lane_thinking_levels(lane: &eva_router::Lane) -> Vec<String> {
    match server_effort::place(lane) {
        Some((address, model)) => owned(&server_effort::choices(&address, &model)),
        None => owned(&eva_turns::lane_levels(lane)),
    }
}

pub(crate) fn lane_default_thinking(lane: &eva_router::Lane) -> String {
    match server_effort::place(lane) {
        Some((address, model)) => server_effort::usual(&address, &model, &lane.limits.thinking_level),
        None if lane.limits.thinking_level.trim().is_empty() && !matches!(lane.kind, eva_router::LaneKind::Vertex { .. }) =>
            eva_turns::preferred_effort(&eva_turns::lane_levels(lane)).into(),
        None => eva_router::clamp_effort(&eva_turns::lane_levels(lane), &lane.limits.thinking_level).into(),
    }
}

/// The level that the model of `lane` uses by itself, when nothing is set for it. Empty when a level
/// is set or nobody said which one that is.
pub(crate) fn lane_own_thinking(lane: &eva_router::Lane) -> String {
    let model = match &lane.kind {
        eva_router::LaneKind::Vertex { model, .. }
        | eva_router::LaneKind::OpenAi { model, .. }
        | eva_router::LaneKind::Codex { model, .. }
        | eva_router::LaneKind::ChatGpt { model, .. } => model,
        eva_router::LaneKind::Cli { .. } => return String::new(),
    };
    if lane_default_thinking(lane).is_empty() { eva_turns::own_level(lane, model) } else { String::new() }
}

/// "Team account · gemini-4-neon", or only the name when it says the model already.
fn named_model(label: &str, model: &str) -> String {
    let short = short_model_label(model);
    let letters = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    if letters(label).contains(&letters(&short)) { label.to_owned() } else { format!("{label} · {short}") }
}

fn short_model_label(model: &str) -> String {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let after_slash = trimmed.rsplit_once('/').map_or(trimmed, |(_, rhs)| rhs);
    after_slash
        .strip_suffix("@default")
        .unwrap_or(after_slash)
        .to_string()
}

fn split_selector_thinking(raw: &str) -> (String, String) {
    let trimmed = raw.trim();
    if let Some((base, suffix)) = trimmed.rsplit_once(':') {
        let lower = suffix.trim().to_ascii_lowercase();
        if base.contains('/')
            && matches!(
                lower.as_str(),
                "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        {
            return (base.trim().to_string(), lower);
        }
    }
    (trimmed.to_string(), String::new())
}

fn normalize_thinking(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "" | "auto" | "default") {
        String::new()
    } else {
        lower
    }
}

fn resolve_omp_default(caps: &OmpCapabilities) -> (Option<String>, Option<String>) {
    if let Some(preset) = caps
        .presets
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case("default"))
    {
        if let Some(model) = preset.default_model.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let (base, suffixed) = split_selector_thinking(model);
            let think = preset
                .thinking_level
                .as_deref()
                .map(normalize_thinking)
                .filter(|s| !s.is_empty())
                .or_else(|| (!suffixed.is_empty()).then_some(suffixed))
                .or_else(|| {
                    caps.default_thinking_level
                        .as_deref()
                        .map(normalize_thinking)
                        .filter(|s| !s.is_empty())
                });
            return (Some(base), think);
        }
    }
    let model = caps
        .default_model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let think = caps
        .default_thinking_level
        .as_deref()
        .map(normalize_thinking)
        .filter(|s| !s.is_empty());
    (model, think)
}

fn omp_model_label(selector: &str, models: &[OmpAvailableModel]) -> String {
    if let Some(found) = models.iter().find(|m| m.selector == selector) {
        if !found.name.is_empty() {
            return found.name.clone();
        }
        return found.id.clone();
    }
    short_model_label(selector)
}

fn category_rank(category: &str) -> u8 {
    match category {
        CATEGORY_SUBSCRIPTION => 0,
        CATEGORY_FEDERATED => 1,
        CATEGORY_CLOUD => 2,
        CATEGORY_LOCAL => 3,
        _ => 4,
    }
}

pub(crate) fn build(input: CatalogInput<'_>) -> CatalogBundle {
    let effective_lanes = input.cfg.effective_lanes();
    // Saved Google models and the models of a ChatGPT sign-in can be picked, but are no automatic
    // fallbacks.
    let mut extra = input.db.map(|db| crate::vertex_accounts::choices(input.cfg, db)).unwrap_or_default();
    extra.extend(input.db.into_iter().flat_map(|db| crate::agent_profiles::lent::pickable(input.cfg, db)));
    extra.retain(|lane| !effective_lanes.iter().any(|known| known.id == lane.id));
    let ready_lane_ids: HashSet<String> = input
        .cfg
        .ready_lanes()
        .into_iter()
        .map(|l| l.id)
        .collect();
    let shared_ids: HashSet<&str> = input
        .shared_providers
        .iter()
        .map(|p| p.id.as_str())
        .collect();

    let lane_is_ready = |lane: &eva_router::Lane| -> bool {
        if !lane.enabled || lane.kind.has_google_key() && !lane.kind.can_ask_google() {
            return false;
        }
        if extra.iter().any(|known| known.id == lane.id) {
            return true;
        }
        ready_lane_ids.contains(&lane.id)
            && input.lane_reachability.is_none_or(|map| map.get(&lane.id).copied().unwrap_or(false))
    };

    // 1. Build fallback_order from non-CLI effective lanes (excluding duplicated shared providers).
    let mut fallback_order = Vec::new();
    for lane in &effective_lanes {
        if matches!(lane.kind, eva_router::LaneKind::Cli { .. })
            || !lane.matches_purpose(eva_router::ModelPurpose::Reasoning)
            || shared_ids.contains(lane.id.as_str())
        {
            continue;
        }
        let (cat, _cat_label, _auth, prov_label, model) = classify_lane(lane);
        let ready = lane_is_ready(lane);
        fallback_order.push(FallbackLaneSummary {
            id: lane.id.clone(),
            label: lane.display_label(&lane.id).to_string(),
            category: cat.to_string(),
            provider: prov_label.to_string(),
            model,
            thinking_level: lane_default_thinking(lane),
            on: lane.enabled,
            ready,
            is_first: false,
        });
    }

    let (omp_default_model, omp_default_thinking) = resolve_omp_default(input.omp_caps);
    let omp_installed = input.omp_caps.installed
        || input.sign_in_options["omp"]["installed"].as_bool() == Some(true);
    let omp_ready = omp_installed && omp_usable(input.omp_caps);
    let omp_no_model = if input.omp_pending { "Checking OMP models" } else { "Choose an OMP model" };

    // Helper to look up a saved connection by connection_id (`shared:...` or `mc_...`).
    let lookup_connection = |conn_id: &str| -> Option<(
        &'static str,
        &'static str,
        String,
        String,
        String,
        String,
        String,
        bool,
    )> {
        if let Some(sp) = input
            .shared_providers
            .iter()
            .find(|p| p.connection_id() == conn_id)
        {
            let (cat, cat_label, _auth) = classify_shared_provider(sp);
            let ready = sp.supported() && !input.unavailable_ids.contains(conn_id);
            return Some((
                cat,
                cat_label,
                sp.provider.clone(),
                sp.provider_name().to_string(),
                sp.model.clone(),
                named_model(&sp.label, &sp.model),
                shared_provider_default_thinking(sp),
                ready,
            ));
        }
        if let Some((id, label, ready)) = input
            .managed_connections
            .iter()
            .find(|(id, _, _)| id == conn_id)
        {
            return Some((
                CATEGORY_FEDERATED,
                "OpenRouter",
                "openrouter".into(),
                "OpenRouter".into(),
                crate::model_connections::MODEL.into(),
                format!("{label} · {}", crate::model_connections::MODEL),
                String::new(),
                *ready && !input.unavailable_ids.contains(id),
            ));
        }
        None
    };

    let preferred_vp_for = |agent: &str| -> Option<&Value> {
        input.vendor_profiles.iter().find(|vp| {
            vp.get("preferred").and_then(Value::as_bool) == Some(true)
                && vp.get("agent").and_then(Value::as_str) == Some(agent)
        })
    };

    let native_preset = input.db.and_then(|db| eva_helpers::presets::selected(&db.data_dir(), None).ok().flatten());
    let resolve_native_lane = |pinned_preset: Option<&str>| -> Option<&eva_router::Lane> {
        let non_cli = effective_lanes.iter().filter(|l| {
            crate::work_sessions::native_tool_lane(l) && !shared_ids.contains(l.id.as_str())
        });
        if let Some(lane_id) = pinned_preset.and_then(|p| p.strip_prefix("lane:")) {
            return non_cli.chain(&extra).find(|l| l.id == lane_id);
        }
        if let Some(p) = &native_preset {
            return non_cli.into_iter().find(|l| l.id == p.primary);
        }
        let only_first = input.cfg.only_first_answers(&effective_lanes);
        non_cli
            .clone()
            .find(|l| only_first || ready_lane_ids.contains(&l.id))
            .or_else(|| non_cli.into_iter().next())
    };

    // 2. Resolve Active Chat summary.
    let chat_engine_enum = input.cfg.effective_chat_engine();
    let chat_engine = chat_engine_enum.as_str().to_string();
    let chat_harness_key = match chat_engine_enum {
        ChatEngine::Harness | ChatEngine::Classic => "eva",
        _ => chat_engine.as_str(),
    };
    let chat_default_conn = input.default_harnesses[chat_harness_key]["connection_id"]
        .as_str()
        .unwrap_or("")
        .trim();
    let chat_default_preset = input.default_harnesses[chat_harness_key]["preset"]
        .as_str()
        .unwrap_or("")
        .trim();

    let active_chat = if let Some(vp) = preferred_vp_for(&chat_engine) {
        let model = vp["model"].as_str().unwrap_or("").to_string();
        let label = vp["label"].as_str().unwrap_or("Account");
        let billing = vp["billing"].as_str().unwrap_or(engine_label(&chat_engine));
        ActiveChatSummary {
            engine: chat_engine.clone(),
            engine_label: engine_label(&chat_engine).into(),
            category: CATEGORY_SUBSCRIPTION.into(),
            category_label: "Subscription".into(),
            provider: chat_engine.clone(),
            provider_label: billing.into(),
            model: model.clone(),
            model_label: if !model.is_empty() {
                named_model(&label, &model)
            } else {
                label.to_string()
            },
            thinking_level: String::new(),
            account_id: vp["id"].as_str().unwrap_or("").into(),
            preset: "default".into(),
            ready: vp["ready"].as_bool() == Some(true),
        }
    } else if !chat_default_conn.is_empty() {
        if let Some((cat, cat_label, prov, prov_label, model, model_label, think, ready)) =
            lookup_connection(chat_default_conn)
        {
            ActiveChatSummary {
                engine: chat_engine.clone(),
                engine_label: engine_label(&chat_engine).into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: prov,
                provider_label: prov_label,
                model,
                model_label,
                thinking_level: think,
                account_id: chat_default_conn.into(),
                preset: if chat_default_preset.is_empty() {
                    "default".into()
                } else {
                    chat_default_preset.into()
                },
                ready,
            }
        } else {
            ActiveChatSummary {
                engine: chat_engine.clone(),
                engine_label: engine_label(&chat_engine).into(),
                category: CATEGORY_FEDERATED.into(),
                category_label: "Account".into(),
                provider: String::new(),
                provider_label: "Unavailable account".into(),
                model: String::new(),
                model_label: "Account unavailable".into(),
                thinking_level: String::new(),
                account_id: chat_default_conn.into(),
                preset: chat_default_preset.into(),
                ready: false,
            }
        }
    } else if chat_engine_enum == ChatEngine::Omp {
        // An unnamed chat uses the owner's pick for this program, even when OMP itself
        // starts with another model. Keep OMP's own default separate for Work and presets.
        let chosen = input.db.and_then(|db| crate::local::menu::defaults(&db.open_conn().ok()?).chat)
            .filter(|pick| pick.route.engine == "omp" && pick.route.profile.is_empty() && !pick.route.model.is_empty());
        if let Some(selector) = chosen.as_ref().map(|pick| &pick.route.model).or(omp_default_model.as_ref()) {
            let prov = selector
                .split_once('/')
                .map(|(p, _)| p)
                .unwrap_or("omp");
            let (cat, cat_label, _auth) = classify_omp_provider(prov);
            ActiveChatSummary {
                engine: "omp".into(),
                engine_label: "OMP".into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: prov.into(),
                provider_label: format_provider_label(prov),
                model: selector.clone(),
                model_label: omp_model_label(selector, &input.omp_caps.models),
                thinking_level: chosen.as_ref().map_or_else(|| omp_default_thinking.clone().unwrap_or_default(), |pick| pick.effort.clone()),
                account_id: String::new(),
                preset: "default".into(),
                ready: omp_ready,
            }
        } else {
            ActiveChatSummary {
                engine: "omp".into(),
                engine_label: "OMP".into(),
                category: CATEGORY_SUBSCRIPTION.into(),
                category_label: "Subscription".into(),
                provider: "omp".into(),
                provider_label: "OMP".into(),
                model: String::new(),
                model_label: if omp_ready { "OMP default" } else { omp_no_model }.into(),
                thinking_level: omp_default_thinking.clone().unwrap_or_default(),
                account_id: String::new(),
                preset: "default".into(),
                ready: omp_ready,
            }
        }
    } else if matches!(chat_engine_enum, ChatEngine::Harness | ChatEngine::Classic) {
        if let Some(lane) = resolve_native_lane(
            (!chat_default_preset.is_empty()).then_some(chat_default_preset),
        ) {
            let (cat, cat_label, _auth, prov_label, model) = classify_lane(lane);
            ActiveChatSummary {
                engine: chat_engine.clone(),
                engine_label: engine_label(&chat_engine).into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: match &lane.kind {
                    eva_router::LaneKind::Vertex { .. } => "google-vertex".into(),
                    eva_router::LaneKind::OpenAi { .. } => "openai".into(),
                    eva_router::LaneKind::Codex { .. } => "codex".into(),
                    eva_router::LaneKind::ChatGpt { .. } => "chatgpt".into(),
                    eva_router::LaneKind::Cli { .. } => "cli".into(),
                },
                provider_label: prov_label.into(),
                model: model.clone(),
                model_label: short_model_label(&model),
                thinking_level: lane_default_thinking(lane),
                account_id: String::new(),
                preset: format!("lane:{}", lane.id),
                ready: lane_is_ready(lane),
            }
        } else {
            ActiveChatSummary {
                engine: chat_engine.clone(),
                engine_label: engine_label(&chat_engine).into(),
                category: CATEGORY_LOCAL.into(),
                category_label: "Unconfigured".into(),
                provider: String::new(),
                provider_label: "No model ready".into(),
                model: String::new(),
                model_label: "No model configured".into(),
                thinking_level: String::new(),
                account_id: String::new(),
                preset: String::new(),
                ready: false,
            }
        }
    } else {
        let installed = input.sign_in_options[&chat_engine]["installed"].as_bool() == Some(true);
        let ready = installed
            && match chat_engine_enum {
                ChatEngine::Freehand => cfg!(unix) && input.freehand_turbo,
                ChatEngine::Pi => false,
                _ => true,
            };
        ActiveChatSummary {
            engine: chat_engine.clone(),
            engine_label: engine_label(&chat_engine).into(),
            category: CATEGORY_SUBSCRIPTION.into(),
            category_label: "Subscription".into(),
            provider: chat_engine.clone(),
            provider_label: engine_label(&chat_engine).into(),
            model: String::new(),
            model_label: format!("{} default", engine_label(&chat_engine)),
            thinking_level: String::new(),
            account_id: String::new(),
            preset: "default".into(),
            ready,
        }
    };

    // 3. Resolve Active Work summary.
    let eva_has_native = resolve_native_lane(None).is_some()
        || !input.default_harnesses["eva"]["connection_id"]
            .as_str()
            .unwrap_or("")
            .is_empty();
    let can_start = |agent: &str| {
        let option = &input.sign_in_options[agent];
        option["installed"].as_bool() == Some(true) && option["sign_in"] != "signed_out"
    };

    // OMP leads only when it can work, or when the owner chose it.
    let omp_chosen = input.omp_pending || !input.omp_work_preset.trim().is_empty()
        || ["connection_id", "preset"].iter().any(|key| {
            input.default_harnesses["omp"][key].as_str().is_some_and(|value| !value.trim().is_empty())
        });
    let work_harness = if omp_installed && (omp_ready || omp_chosen) {
        "omp"
    } else if eva_has_native && chat_engine_enum == ChatEngine::Harness {
        "eva"
    } else if can_start("claude") {
        "claude"
    } else if can_start("codex") {
        "codex"
    } else {
        "eva"
    };

    let work_default_conn = input.default_harnesses[work_harness]["connection_id"]
        .as_str()
        .unwrap_or("")
        .trim();
    let work_default_preset = input.default_harnesses[work_harness]["preset"]
        .as_str()
        .unwrap_or("")
        .trim();

    // The owner's own choice in the model menu comes first, while its account is still there.
    let picked_work = input.db.and_then(crate::local::menu::work_default).and_then(|pick| {
        let work = &pick.route.work;
        let engine = work.harness.as_str();
        let base = |category: &str, category_label: &str, provider: String, provider_label: String,
                    model: String, model_label: String, thinking: String, account: String, ready: bool| ActiveWorkSummary {
            harness: engine.into(),
            harness_label: engine_label(engine).into(),
            category: category.into(),
            category_label: category_label.into(),
            provider,
            provider_label,
            model,
            model_label,
            thinking_level: if pick.effort.is_empty() { thinking } else { pick.effort.clone() },
            account_id: account,
            preset: if work.preset.is_empty() { "default".into() } else { work.preset.clone() },
            ready,
        };
        if !work.model_connection.is_empty() {
            let vp = input.vendor_profiles.iter().find(|vp| vp["id"] == work.model_connection)?;
            let label = vp["label"].as_str().unwrap_or("Account");
            return Some(base(CATEGORY_SUBSCRIPTION, "Subscription", engine.into(),
                vp["billing"].as_str().unwrap_or(engine_label(engine)).into(), work.model.clone(),
                named_model(&label, &work.model), String::new(), work.model_connection.clone(), vp["ready"] == true));
        }
        match engine {
            "eva" => {
                let id = work.preset.strip_prefix("lane:")?;
                if let Some(sp) = input.shared_providers.iter().find(|p| p.id == id) {
                    let (cat, cat_label, prov, prov_label, model, label, thinking, ready) = lookup_connection(&sp.connection_id())?;
                    return Some(base(cat, cat_label, prov, prov_label, model, label, thinking, sp.connection_id(), ready));
                }
                let lane = resolve_native_lane(Some(&work.preset))?;
                let (cat, cat_label, _, prov_label, model) = classify_lane(lane);
                let label = short_model_label(&model);
                Some(base(cat, cat_label, prov_label.to_ascii_lowercase(), prov_label.into(), model, label,
                    lane_default_thinking(lane), String::new(), lane_is_ready(lane)))
            }
            "omp" => {
                let provider = work.preset.split_once('/')?.0;
                let (cat, cat_label, _) = classify_omp_provider(provider);
                omp_installed.then(|| base(cat, cat_label, provider.into(), format_provider_label(provider), work.preset.clone(),
                    omp_model_label(&work.preset, &input.omp_caps.models), String::new(), String::new(), omp_ready))
            }
            _ => can_start(engine).then(|| base(CATEGORY_SUBSCRIPTION, "Subscription", engine.into(), engine_label(engine).into(),
                work.model.clone(), short_model_label(&work.model), String::new(), String::new(), true)),
        }
    });

    let active_work = if let Some(picked) = picked_work {
        picked
    } else if work_harness == "omp" && !input.omp_work_preset.trim().is_empty() {
        let saved = input.omp_work_preset.trim();
        if let Some(p) = input.omp_caps.presets.iter().find(|p| p.name == saved) {
            let raw_model = p.default_model.as_deref().unwrap_or("");
            let (base, suffixed) = split_selector_thinking(raw_model);
            let prov = base.split_once('/').map(|(pr, _)| pr).unwrap_or("omp");
            let (cat, cat_label, _auth) = classify_omp_provider(prov);
            let think = p
                .thinking_level
                .as_deref()
                .map(normalize_thinking)
                .filter(|s| !s.is_empty())
                .unwrap_or(suffixed);
            ActiveWorkSummary {
                harness: "omp".into(),
                harness_label: "OMP".into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: prov.into(),
                provider_label: format_provider_label(prov),
                model: base.clone(),
                model_label: if base.is_empty() {
                    p.name.clone()
                } else {
                    format!("{} · {}", p.name, omp_model_label(&base, &input.omp_caps.models))
                },
                thinking_level: think,
                account_id: String::new(),
                preset: p.name.clone(),
                ready: omp_ready && input.omp_caps.preset_model(p).is_ok(),
            }
        } else if saved.contains('/') {
            let (base, think) = split_selector_thinking(saved);
            let prov = base.split_once('/').map(|(pr, _)| pr).unwrap_or("omp");
            let (cat, cat_label, _auth) = classify_omp_provider(prov);
            ActiveWorkSummary {
                harness: "omp".into(),
                harness_label: "OMP".into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: prov.into(),
                provider_label: format_provider_label(prov),
                model: base.clone(),
                model_label: omp_model_label(&base, &input.omp_caps.models),
                thinking_level: think,
                account_id: String::new(),
                preset: saved.to_string(),
                ready: omp_ready,
            }
        } else {
            ActiveWorkSummary {
                harness: "omp".into(),
                harness_label: "OMP".into(),
                category: CATEGORY_SUBSCRIPTION.into(),
                category_label: "Subscription".into(),
                provider: "omp".into(),
                provider_label: "OMP".into(),
                model: String::new(),
                model_label: saved.to_string(),
                thinking_level: String::new(),
                account_id: String::new(),
                preset: saved.to_string(),
                ready: omp_ready,
            }
        }
    } else if let Some(vp) = preferred_vp_for(work_harness) {
        let model = vp["model"].as_str().unwrap_or("").to_string();
        let label = vp["label"].as_str().unwrap_or("Account");
        let billing = vp["billing"].as_str().unwrap_or(engine_label(work_harness));
        ActiveWorkSummary {
            harness: work_harness.into(),
            harness_label: engine_label(work_harness).into(),
            category: CATEGORY_SUBSCRIPTION.into(),
            category_label: "Subscription".into(),
            provider: work_harness.into(),
            provider_label: billing.into(),
            model: model.clone(),
            model_label: if !model.is_empty() {
                named_model(&label, &model)
            } else {
                label.to_string()
            },
            thinking_level: String::new(),
            account_id: vp["id"].as_str().unwrap_or("").into(),
            preset: "default".into(),
            ready: vp["ready"].as_bool() == Some(true),
        }
    } else if !work_default_conn.is_empty() {
        if let Some((cat, cat_label, prov, prov_label, model, model_label, think, ready)) =
            lookup_connection(work_default_conn)
        {
            ActiveWorkSummary {
                harness: work_harness.into(),
                harness_label: engine_label(work_harness).into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: prov,
                provider_label: prov_label,
                model,
                model_label,
                thinking_level: think,
                account_id: work_default_conn.into(),
                preset: if work_default_preset.is_empty() {
                    "default".into()
                } else {
                    work_default_preset.into()
                },
                ready,
            }
        } else {
            ActiveWorkSummary {
                harness: work_harness.into(),
                harness_label: engine_label(work_harness).into(),
                category: CATEGORY_FEDERATED.into(),
                category_label: "Account".into(),
                provider: String::new(),
                provider_label: "Unavailable account".into(),
                model: String::new(),
                model_label: "Account unavailable".into(),
                thinking_level: String::new(),
                account_id: work_default_conn.into(),
                preset: work_default_preset.into(),
                ready: false,
            }
        }
    } else if work_harness == "omp" {
        if let Some(ref selector) = omp_default_model {
            let prov = selector.split_once('/').map(|(p, _)| p).unwrap_or("omp");
            let (cat, cat_label, _auth) = classify_omp_provider(prov);
            ActiveWorkSummary {
                harness: "omp".into(),
                harness_label: "OMP".into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: prov.into(),
                provider_label: format_provider_label(prov),
                model: selector.clone(),
                model_label: omp_model_label(selector, &input.omp_caps.models),
                thinking_level: omp_default_thinking.clone().unwrap_or_default(),
                account_id: String::new(),
                preset: "default".into(),
                ready: omp_ready,
            }
        } else {
            ActiveWorkSummary {
                harness: "omp".into(),
                harness_label: "OMP".into(),
                category: CATEGORY_SUBSCRIPTION.into(),
                category_label: "Subscription".into(),
                provider: "omp".into(),
                provider_label: "OMP".into(),
                model: String::new(),
                model_label: if omp_ready { "OMP default" } else { omp_no_model }.into(),
                thinking_level: omp_default_thinking.clone().unwrap_or_default(),
                account_id: String::new(),
                preset: "default".into(),
                ready: omp_ready,
            }
        }
    } else if work_harness == "eva" {
        if let Some(lane) = resolve_native_lane(
            (!work_default_preset.is_empty()).then_some(work_default_preset),
        ) {
            let (cat, cat_label, _auth, prov_label, model) = classify_lane(lane);
            ActiveWorkSummary {
                harness: "eva".into(),
                harness_label: "Eva Native".into(),
                category: cat.into(),
                category_label: cat_label.into(),
                provider: match &lane.kind {
                    eva_router::LaneKind::Vertex { .. } => "google-vertex".into(),
                    eva_router::LaneKind::OpenAi { .. } => "openai".into(),
                    eva_router::LaneKind::Codex { .. } => "codex".into(),
                    eva_router::LaneKind::ChatGpt { .. } => "chatgpt".into(),
                    eva_router::LaneKind::Cli { .. } => "cli".into(),
                },
                provider_label: prov_label.into(),
                model: model.clone(),
                model_label: short_model_label(&model),
                thinking_level: lane_default_thinking(lane),
                account_id: String::new(),
                preset: format!("lane:{}", lane.id),
                ready: lane_is_ready(lane),
            }
        } else {
            ActiveWorkSummary {
                harness: "eva".into(),
                harness_label: "Eva Native".into(),
                category: CATEGORY_LOCAL.into(),
                category_label: "Unconfigured".into(),
                provider: String::new(),
                provider_label: "No model ready".into(),
                model: String::new(),
                model_label: "No model configured".into(),
                thinking_level: String::new(),
                account_id: String::new(),
                preset: String::new(),
                ready: false,
            }
        }
    } else {
        ActiveWorkSummary {
            harness: work_harness.into(),
            harness_label: engine_label(work_harness).into(),
            category: CATEGORY_SUBSCRIPTION.into(),
            category_label: "Subscription".into(),
            provider: work_harness.into(),
            provider_label: engine_label(work_harness).into(),
            model: String::new(),
            model_label: format!("{} default", engine_label(work_harness)),
            thinking_level: String::new(),
            account_id: String::new(),
            preset: "default".into(),
            ready: true,
        }
    };

    // 4. Build unified categorized `catalog`.
    let mut catalog: Vec<CatalogItem> = Vec::new();

    // 4a. OMP named presets (config.yml `modelPresets:`).
    for p in &input.omp_caps.presets {
        if p.name.eq_ignore_ascii_case("default") {
            continue;
        }
        let raw_model = p.default_model.as_deref().unwrap_or("");
        let (base_model, suffixed_think) = split_selector_thinking(raw_model);
        let prov = base_model.split_once('/').map(|(pr, _)| pr).unwrap_or("omp");
        let (cat, cat_label, auth) = classify_omp_provider(prov);
        let think = p
            .thinking_level
            .as_deref()
            .map(normalize_thinking)
            .filter(|s| !s.is_empty())
            .unwrap_or(suffixed_think);
        let selection = input.omp_caps.preset_model(p);
        let matched_model = selection.ok();
        let ready = omp_installed && matched_model.is_some();
        let is_chat_default = active_chat.engine == "omp"
            && active_chat.account_id.is_empty()
            && active_chat.preset == p.name;
        let is_work_default = active_work.harness == "omp"
            && active_work.account_id.is_empty()
            && active_work.preset == p.name;
        catalog.push(CatalogItem {
            id: format!("omp_preset:{}", p.name),
            kind: "omp_preset".into(),
            category: cat.into(),
            category_label: cat_label.into(),
            group_label: "OMP Presets".into(),
            auth_source: auth.into(),
            is_default: is_chat_default || is_work_default,
            is_chat_default,
            is_work_default,
            engine: "omp".into(),
            provider: prov.into(),
            provider_label: format_provider_label(prov),
            model: base_model.clone(),
            model_label: if base_model.is_empty() {
                p.name.clone()
            } else {
                format!("{} · {}", p.name, short_model_label(&base_model))
            },
            selector: p.name.clone(),
            connection_id: String::new(),
            account_id: String::new(),
            thinking_levels: matched_model.map(|m| m.thinking.clone()).unwrap_or_default(),
            default_thinking: think,
            reasoning: matched_model.is_some_and(|m| m.reasoning),
            ready,
            can_use_in_chat: ready,
            can_use_in_work: ready,
            can_change_model: false,
            free_only: false,
            detail: selection.err().unwrap_or("OMP saved preset").into(),
        });
    }

    // 4b. OMP live models discovered via sanctioned `omp models --json`.
    for m in &input.omp_caps.models {
        let (cat, cat_label, auth) = classify_omp_provider(&m.provider);
        let prov_label = format_provider_label(&m.provider);
        let is_chat_default = active_chat.engine == "omp"
            && active_chat.account_id.is_empty()
            && !active_chat.model.is_empty()
            && active_chat.model == m.selector;
        let is_work_default = active_work.harness == "omp"
            && active_work.account_id.is_empty()
            && !active_work.model.is_empty()
            && active_work.model == m.selector;
        let default_thinking = if is_chat_default && !active_chat.thinking_level.is_empty() {
            active_chat.thinking_level.clone()
        } else if is_work_default && !active_work.thinking_level.is_empty() {
            active_work.thinking_level.clone()
        } else {
            String::new()
        };
        catalog.push(CatalogItem {
            id: format!("omp:{}", m.selector),
            kind: "omp_model".into(),
            category: cat.into(),
            category_label: cat_label.into(),
            group_label: format!("{prov_label} · OMP"),
            auth_source: auth.into(),
            is_default: is_chat_default || is_work_default,
            is_chat_default,
            is_work_default,
            engine: "omp".into(),
            provider: m.provider.clone(),
            provider_label: prov_label,
            model: m.selector.clone(),
            model_label: if m.name.is_empty() {
                m.id.clone()
            } else {
                m.name.clone()
            },
            selector: m.selector.clone(),
            connection_id: String::new(),
            account_id: String::new(),
            thinking_levels: m.thinking.clone(),
            default_thinking,
            reasoning: m.reasoning || !m.thinking.is_empty(),
            ready: omp_ready,
            can_use_in_chat: true,
            can_use_in_work: true,
            can_change_model: false,
            free_only: m.provider.eq_ignore_ascii_case("openrouter") && is_free_model(&m.id),
            detail: "Ready via OMP".into(),
        });
    }

    // 4c. Linked native vendor profiles (`vp_*`).
    let mut linked_existing_agents: HashSet<String> = HashSet::new();
    for vp in input.vendor_profiles {
        let id = vp["id"].as_str().unwrap_or("");
        let agent = vp["agent"].as_str().unwrap_or("");
        let label = vp["label"].as_str().unwrap_or("Account");
        let billing = vp["billing"].as_str().unwrap_or(engine_label(agent));
        let model = vp["model"].as_str().unwrap_or("");
        let ready = vp["ready"].as_bool() == Some(true);
        let chat_allowed = vp["chat_allowed"].as_bool() != Some(false);
        if vp["existing"].as_bool() == Some(true) {
            linked_existing_agents.insert(agent.to_string());
        }
        let is_chat_default = !active_chat.account_id.is_empty() && active_chat.account_id == id;
        let is_work_default = !active_work.account_id.is_empty() && active_work.account_id == id;
        catalog.push(CatalogItem {
            id: id.to_string(),
            kind: "vendor_profile".into(),
            category: CATEGORY_SUBSCRIPTION.into(),
            category_label: "Subscription".into(),
            group_label: format!("{} · Linked sign-in", engine_label(agent)),
            auth_source: AUTH_LINKED_PROFILE.into(),
            is_default: is_chat_default || is_work_default,
            is_chat_default,
            is_work_default,
            engine: agent.to_string(),
            provider: agent.to_string(),
            provider_label: billing.to_string(),
            model: model.to_string(),
            model_label: if model.is_empty() {
                label.to_string()
            } else {
                named_model(&label, model)
            },
            selector: id.to_string(),
            connection_id: id.to_string(),
            account_id: id.to_string(),
            thinking_levels: Vec::new(),
            default_thinking: String::new(),
            reasoning: false,
            ready,
            can_use_in_chat: chat_allowed,
            can_use_in_work: agent != "pi",
            can_change_model: matches!(agent, "codex" | "pi"),
            free_only: false,
            detail: vp["detail"].as_str().unwrap_or("Linked agent profile").to_string(),
        });
    }

    // 4d. Detected installed host CLIs without an existing linked `vp_*` profile (binary check only, Rule 3).
    for (agent, label, prov_label) in [
        ("claude", "Claude Code", "Claude subscription"),
        ("codex", "Codex CLI", "ChatGPT / Codex subscription"),
        ("freehand", "FreeHand", "FreeHand sign-in"),
        ("agy", "Antigravity", "Google subscription"),
    ] {
        let installed = input.sign_in_options[agent]["installed"].as_bool() == Some(true);
        if !installed || linked_existing_agents.contains(agent) {
            continue;
        }
        let can_chat = match agent {
            "freehand" => cfg!(unix) && input.freehand_turbo,
            _ => true,
        };
        let can_work = match agent {
            "freehand" => cfg!(unix) && input.freehand_turbo,
            "agy" => false,
            _ => true,
        };
        let is_chat_default =
            active_chat.engine == agent && active_chat.account_id.is_empty();
        let is_work_default =
            active_work.harness == agent && active_work.account_id.is_empty();
        catalog.push(CatalogItem {
            id: format!("cli:{agent}"),
            kind: "detected_cli".into(),
            category: CATEGORY_SUBSCRIPTION.into(),
            category_label: "Subscription".into(),
            group_label: "Subscriptions on this PC".into(),
            auth_source: AUTH_EXISTING_SUBSCRIPTION.into(),
            is_default: is_chat_default || is_work_default,
            is_chat_default,
            is_work_default,
            engine: agent.into(),
            provider: agent.into(),
            provider_label: prov_label.into(),
            model: String::new(),
            model_label: format!("{label} (local sign-in)"),
            selector: "default".into(),
            connection_id: String::new(),
            account_id: String::new(),
            thinking_levels: Vec::new(),
            default_thinking: String::new(),
            reasoning: false,
            ready: can_chat || can_work,
            can_use_in_chat: can_chat,
            can_use_in_work: can_work,
            can_change_model: false,
            free_only: false,
            detail: match input.sign_in_options[agent]["sign_in"].as_str() {
                Some("signed_in") => "Signed in on this computer.",
                Some("signed_out") => "Installed, but not signed in on this computer.",
                Some("unclear") => "Installed. Eva could not check the sign-in.",
                _ => "Installed. Sign-in not checked.",
            }.into(),
        });
    }

    // 4e. Saved shared providers & saved child models (`shared:*`).
    for sp in input.shared_providers {
        let conn_id = sp.connection_id();
        let (cat, cat_label, auth) = classify_shared_provider(sp);
        let ready = sp.supported() && !input.unavailable_ids.contains(&conn_id);
        let thinking_levels = shared_provider_thinking_levels(sp);
        let is_chat_default = !active_chat.account_id.is_empty() && active_chat.account_id == conn_id;
        let is_work_default = !active_work.account_id.is_empty() && active_work.account_id == conn_id;
        let parent_label = sp.account_label(input.shared_providers);
        let group_label = if let Some(parent) = parent_label {
            format!("{} · {parent}", sp.provider_name())
        } else if sp.local_server() {
            "Local servers".into()
        } else {
            format!("{} accounts", sp.provider_name())
        };
        let free_only = sp.provider == "openrouter" && is_free_model(&sp.model);
        catalog.push(CatalogItem {
            id: conn_id.clone(),
            kind: "shared_provider".into(),
            category: cat.into(),
            category_label: cat_label.into(),
            group_label,
            auth_source: auth.into(),
            is_default: is_chat_default || is_work_default,
            is_chat_default,
            is_work_default,
            engine: "harness".into(),
            provider: sp.provider.clone(),
            provider_label: sp.provider_name().to_string(),
            model: shared_provider_preset_id(sp),
            model_label: named_model(&sp.label, &sp.model),
            selector: conn_id.clone(),
            connection_id: conn_id,
            account_id: sp.account_id.clone().unwrap_or_else(|| sp.id.clone()),
            reasoning: !thinking_levels.is_empty(),
            thinking_levels,
            default_thinking: shared_provider_default_thinking(sp),
            ready,
            can_use_in_chat: true,
            can_use_in_work: true,
            can_change_model: sp.account_id.is_none(),
            free_only,
            detail: if free_only {
                "OpenRouter Free model selected. Change model to use any OpenRouter model.".into()
            } else if ready {
                "Saved in Models.".into()
            } else {
                "Check this connection in Models.".into()
            },
        });
    }

    // 4f. Managed OpenRouter Free connections (`mc_*`).
    for (id, label, ready) in input.managed_connections {
        let ready = *ready && !input.unavailable_ids.contains(id);
        let is_chat_default = !active_chat.account_id.is_empty() && active_chat.account_id == *id;
        let is_work_default = !active_work.account_id.is_empty() && active_work.account_id == *id;
        catalog.push(CatalogItem {
            id: id.clone(),
            kind: "api_connection".into(),
            category: CATEGORY_FEDERATED.into(),
            category_label: "OpenRouter".into(),
            group_label: "OpenRouter Free accounts".into(),
            auth_source: AUTH_FEDERATED_OAUTH.into(),
            is_default: is_chat_default || is_work_default,
            is_chat_default,
            is_work_default,
            engine: "harness".into(),
            provider: "openrouter".into(),
            provider_label: "OpenRouter".into(),
            model: crate::model_connections::MODEL.into(),
            model_label: format!("{label} · {}", crate::model_connections::MODEL),
            selector: id.clone(),
            connection_id: id.clone(),
            account_id: id.clone(),
            thinking_levels: Vec::new(),
            default_thinking: String::new(),
            reasoning: false,
            ready,
            can_use_in_chat: true,
            can_use_in_work: true,
            can_change_model: false,
            free_only: true,
            detail: "OpenRouter Free account (fixed to free models).".into(),
        });
    }

    // 4g. Configured native lanes and explicitly saved Vertex selections.
    let no_gcloud = crate::vertex_accounts::gcloud_missing();
    for lane in effective_lanes.iter().chain(&extra) {
        if matches!(lane.kind, eva_router::LaneKind::Cli { .. })
            || shared_ids.contains(lane.id.as_str())
        {
            continue;
        }
        let (cat, cat_label, auth, prov_label, model) = classify_lane(lane);
        let ready = lane_is_ready(lane);
        let selector = format!("lane:{}", lane.id);
        let is_chat_default = matches!(chat_engine_enum, ChatEngine::Harness | ChatEngine::Classic)
            && active_chat.account_id.is_empty()
            && active_chat.preset == selector;
        let is_work_default = active_work.harness == "eva"
            && active_work.account_id.is_empty()
            && active_work.preset == selector;
        let thinking_levels = lane_thinking_levels(lane);
        let prov_id = match &lane.kind {
            eva_router::LaneKind::Vertex { .. } => "google-vertex",
            eva_router::LaneKind::OpenAi { .. } if cat == CATEGORY_FEDERATED => "openrouter",
            eva_router::LaneKind::OpenAi { .. } if cat == CATEGORY_LOCAL => "local",
            eva_router::LaneKind::OpenAi { .. } => "openai",
            eva_router::LaneKind::Codex { .. } => "codex",
            eva_router::LaneKind::ChatGpt { .. } => "chatgpt",
            eva_router::LaneKind::Cli { .. } => "cli",
        };
        let label = lane.display_label(&lane.id);
        catalog.push(CatalogItem {
            id: selector.clone(),
            kind: "lane".into(),
            category: cat.into(),
            category_label: cat_label.into(),
            group_label: if cat == CATEGORY_CLOUD && auth == AUTH_GOOGLE_ADC {
                "Google Vertex AI · Eva Native".into()
            } else if cat == CATEGORY_LOCAL {
                "Local models · Eva Native".into()
            } else {
                format!("{prov_label} · Eva Native")
            },
            auth_source: auth.into(),
            is_default: is_chat_default || is_work_default,
            is_chat_default,
            is_work_default,
            engine: "harness".into(),
            provider: prov_id.into(),
            provider_label: prov_label.into(),
            model: model.clone(),
            model_label: if label.eq_ignore_ascii_case(&model) {
                short_model_label(&model)
            } else {
                named_model(&label, &model)
            },
            selector,
            connection_id: String::new(),
            account_id: String::new(),
            reasoning: !thinking_levels.is_empty(),
            thinking_levels,
            default_thinking: lane_default_thinking(lane),
            ready,
            can_use_in_chat: lane.enabled,
            can_use_in_work: lane.enabled,
            can_change_model: false,
            free_only: cat == CATEGORY_FEDERATED && is_free_model(&model),
            detail: if !lane.enabled {
                "Disabled in model order.".into()
            } else if lane.kind.has_google_key() && !ready {
                eva_router::GOOGLE_KEY_MISSING.into()
            } else if lane.kind.has_google_key() {
                "Google Vertex AI, with an API key.".into()
            } else if auth == AUTH_GOOGLE_ADC && no_gcloud {
                "Google credentials found, but gcloud is not available to Eva.".into()
            } else if auth == AUTH_GOOGLE_ADC {
                "Google Vertex AI, through the Google sign-in on this computer.".into()
            } else if matches!(lane.kind, eva_router::LaneKind::Codex { .. }) {
                "Your ChatGPT plan, through the Codex sign-in on this computer.".into()
            } else if matches!(lane.kind, eva_router::LaneKind::ChatGpt { .. }) {
                "Using ChatGPT plan, with Eva's own sign-in.".into()
            } else if cat == CATEGORY_LOCAL {
                "Local model server.".into()
            } else {
                "Set up in Eva.".into()
            },
        });
    }

    // 5. Sort deterministically: active defaults first -> ready -> category order -> group -> label.
    catalog.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| b.is_chat_default.cmp(&a.is_chat_default))
            .then_with(|| b.is_work_default.cmp(&a.is_work_default))
            .then_with(|| b.ready.cmp(&a.ready))
            .then_with(|| category_rank(&a.category).cmp(&category_rank(&b.category)))
            .then_with(|| a.group_label.to_lowercase().cmp(&b.group_label.to_lowercase()))
            .then_with(|| a.model_label.to_lowercase().cmp(&b.model_label.to_lowercase()))
            .then_with(|| a.id.cmp(&b.id))
    });

    let omp_presets: Vec<Value> = input
        .omp_caps
        .presets
        .iter()
        .map(|p| {
            let problem = input.omp_caps.preset_model(p).err();
            json!({
                "name": p.name,
                "model": p.default_model,
                "thinking_level": p.thinking_level,
                "ready": omp_installed && problem.is_none(),
                "detail": problem,
            })
        })
        .collect();

    let _ = input.db;
    let native_first = resolve_native_lane(None).map(|lane| lane.id.clone());
    if let Some(first) = fallback_order.iter_mut().find(|l| native_first.as_ref() == Some(&l.id)) {
        first.is_first = true;
    }

    CatalogBundle {
        native_first,
        active_summary: ActiveSummary {
            chat: active_chat,
            work: active_work,
            fallback_order,
        },
        catalog,
        omp_models: input.omp_caps.models.clone(),
        omp_presets,
        omp_default_model,
        omp_default_thinking,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eva_local::presets::{OmpAvailableModel, OmpCapabilities, OmpPreset};

    #[test]
    fn a_model_is_named_once_when_its_label_says_the_same() {
        assert_eq!(named_model("Gemini 4 Neon", "gemini-4-neon"), "Gemini 4 Neon");
        assert_eq!(named_model("Team account", "google/gemini-4-neon@default"), "Team account · gemini-4-neon");
    }

    #[test]
    fn catalog_categorizes_sorts_and_resolves_active_summary_without_echoing_forbidden_markers() {
        let cfg: EvaConfig = toml::from_str(
            r#"
chat_engine = "omp"

[[lanes]]
id = "vertex-main"
label = "Vertex Main"
kind = "vertex"
enabled = true
project_id = "example-project"
location = "global"
model = "gemini-4-neon"
thinking_level = "xhigh"

[[lanes]]
id = "local-llm"
label = "Local LLM"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:8080/v1"
model = "local-demo-7b"
"#,
        )
        .unwrap();

        let omp_caps = OmpCapabilities {
            installed: true,
            version: "19.5.0".into(),
            supports_preset: true,
            default_model: Some("google-vertex/gemini-4-neon".into()),
            default_thinking_level: Some("xhigh".into()),
            presets: vec![
                OmpPreset {
                    name: "fast".into(),
                    default_model: Some("openai-codex/gpt-5.3-codex".into()),
                    thinking_level: Some("medium".into()),
                    model_roles: Default::default(),
                },
                OmpPreset {
                    name: "moved".into(),
                    default_model: Some("other/gpt-5.3-codex:medium".into()),
                    thinking_level: None,
                    model_roles: Default::default(),
                },
            ],
            models: vec![
                OmpAvailableModel {
                    provider: "google-vertex".into(),
                    id: "gemini-4-neon".into(),
                    model: "gemini-4-neon".into(),
                    selector: "google-vertex/gemini-4-neon".into(),
                    name: "Gemini 4 Neon".into(),
                    reasoning: true,
                    thinking: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
                },
                OmpAvailableModel {
                    provider: "openai-codex".into(),
                    id: "gpt-5.3-codex".into(),
                    model: "gpt-5.3-codex".into(),
                    selector: "openai-codex/gpt-5.3-codex".into(),
                    name: "GPT-5.3 Codex".into(),
                    reasoning: true,
                    thinking: vec!["low".into(), "high".into(), "xhigh".into()],
                },
                OmpAvailableModel {
                    provider: "openrouter".into(),
                    id: "openrouter/auto".into(),
                    model: "openrouter/auto".into(),
                    selector: "openrouter/openrouter/auto".into(),
                    name: "OpenRouter Auto".into(),
                    reasoning: true,
                    thinking: vec!["low".into(), "high".into()],
                },
            ],
            ..Default::default()
        };

        let shared = vec![SharedProviderRecord {
            account_id: None,
            id: "or-demo".into(),
            label: "Demo Router".into(),
            provider: "openrouter".into(),
            base_url: crate::model_connections::ENDPOINT.into(),
            model: "openrouter/free".into(),
            reasoning_effort: "auto".into(),
            vault_slot: "lane:or-demo".into(),
            keyless: false,
            enabled: true,
            created_at: String::new(),
        }];

        let sign_in = json!({
            "omp": { "installed": true },
            "claude": { "installed": true },
            "codex": { "installed": false },
            "freehand": { "installed": false },
            "agy": { "installed": true }
        });

        let bundle = build(CatalogInput {
            cfg: &cfg,
            db: None,
            shared_providers: &shared,
            managed_connections: &[("mc_0123456789abcdef0123456789abcdef".into(), "Free".into(), true)],
            vendor_profiles: &[],
            default_harnesses: &json!({}),
            sign_in_options: &sign_in,
            omp_caps: &omp_caps,
            omp_pending: false,
            omp_work_preset: "",
            unavailable_ids: &HashSet::new(),
            lane_reachability: None,
            freehand_turbo: false,
        });

        assert_eq!(bundle.active_summary.chat.engine, "omp");
        assert_eq!(bundle.active_summary.chat.model, "google-vertex/gemini-4-neon");
        assert_eq!(bundle.active_summary.chat.thinking_level, "xhigh");
        assert_eq!(bundle.active_summary.work.harness, "omp");
        assert_eq!(bundle.active_summary.work.model, "google-vertex/gemini-4-neon");
        assert_eq!(bundle.active_summary.fallback_order.len(), 2);
        assert!(bundle.active_summary.fallback_order[0].is_first);

        // Active default floats to the very top of `catalog`.
        assert_eq!(bundle.catalog[0].id, "omp:google-vertex/gemini-4-neon");
        assert!(bundle.catalog[0].is_default);
        assert!(bundle.catalog[0].is_chat_default);
        assert!(bundle.catalog[0].is_work_default);

        // Categories and flags match the contract.
        let moved = bundle.catalog.iter().find(|i| i.id == "omp_preset:moved").unwrap();
        assert!(!moved.ready && !moved.can_use_in_chat && !moved.can_use_in_work);
        assert!(moved.detail.contains("provider"));
        assert_eq!(bundle.omp_presets[0]["ready"], true);
        assert_eq!(bundle.omp_presets[1]["ready"], false);
        assert_eq!(bundle.omp_presets[1]["model"], "other/gpt-5.3-codex:medium");
        let codex = bundle.catalog.iter().find(|i| i.id == "omp:openai-codex/gpt-5.3-codex").unwrap();
        assert_eq!(codex.category, CATEGORY_SUBSCRIPTION);
        assert_eq!(codex.auth_source, AUTH_EXISTING_SUBSCRIPTION);

        let claude = bundle.catalog.iter().find(|i| i.id == "cli:claude").unwrap();
        assert_eq!(claude.kind, "detected_cli");
        assert_eq!(claude.category, CATEGORY_SUBSCRIPTION);
        let antigravity = bundle.catalog.iter().find(|i| i.id == "cli:agy").unwrap();
        assert!(antigravity.can_use_in_chat && !antigravity.can_use_in_work);

        let shared_item = bundle.catalog.iter().find(|i| i.id == "shared:or-demo").unwrap();
        assert_eq!(shared_item.category, CATEGORY_FEDERATED);
        assert!(shared_item.can_change_model);
        assert!(shared_item.free_only);

        let mc_item = bundle.catalog.iter().find(|i| i.kind == "api_connection").unwrap();
        assert!(!mc_item.can_change_model);
        assert!(mc_item.free_only);

        // Anti-echo check matching model_connections/tests/api.rs invariants.
        let serialized = serde_json::to_string(&json!({
            "active_summary": bundle.active_summary,
            "catalog": bundle.catalog,
        }))
        .unwrap()
        .to_ascii_lowercase();
        for forbidden in ["api_key", "https://openrouter.ai/api/v1", "127.0.0.1:8080", "approved", "vault"] {
            assert!(!serialized.contains(forbidden), "unexpected substring `{forbidden}` in catalog");
        }
    }

    #[test]
    fn saved_omp_preset_stays_visible_but_unavailable_without_omp() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.yml");
        std::fs::write(&path, "modelPresets:\n  coding:\n    modelRoles:\n      default: vendor/main\n      plan: vendor/large:high\n").unwrap();
        let caps = omp_catalog(None, Some(&path), false);
        let bundle = build(CatalogInput {
            cfg: &EvaConfig::default(), db: None, shared_providers: &[], managed_connections: &[], vendor_profiles: &[],
            default_harnesses: &json!({}), sign_in_options: &json!({}),
            omp_caps: &caps, omp_pending: false, omp_work_preset: "", unavailable_ids: &HashSet::new(),
            lane_reachability: None, freehand_turbo: false,
        });
        let item = bundle.catalog.iter().find(|i| i.id == "omp_preset:coding").unwrap();
        assert_eq!(item.model, "vendor/main");
        assert!(!item.ready && !item.can_use_in_chat && !item.can_use_in_work);
        assert!(item.detail.contains("Install OMP"));
        assert!(!omp_usable(&caps));
    }

    #[test]
    fn a_probe_does_not_replace_the_default_or_restore_a_missing_key() {
        let mut cfg = EvaConfig::default();
        cfg.chat_engine = ChatEngine::Harness;
        for id in ["first", "second"] {
            cfg.lanes.push(crate::tests::make_openai_lane(id, id, "http://127.0.0.1:8080/v1", id, false));
        }
        let report = |cfg: &EvaConfig, reached: bool| {
            let probes = HashMap::from([("first".into(), reached), ("second".into(), true)]);
            build(CatalogInput {
                cfg, db: None, shared_providers: &[], managed_connections: &[], vendor_profiles: &[],
                default_harnesses: &json!({}), sign_in_options: &json!({}),
                omp_caps: &OmpCapabilities::default(), omp_pending: false, omp_work_preset: "",
                unavailable_ids: &HashSet::new(), lane_reachability: Some(&probes), freehand_turbo: false,
            })
        };
        let observed = report(&cfg, false);
        assert_eq!(observed.active_summary.chat.model, "first");
        assert!(!observed.active_summary.chat.ready);
        cfg.lanes[0].api_key_env = "DEMO_ABSENT".into();
        cfg.resolve_lane_keys_with(|_| None, &eva_plugins::MemoryVault::new());
        let stale = report(&cfg, true);
        assert_eq!(stale.active_summary.chat.model, "second");
        assert!(!stale.active_summary.fallback_order[0].ready);
        assert!(stale.active_summary.fallback_order[1].is_first);
    }

    #[test]
    fn omp_leads_only_with_a_model_or_the_owners_choice() {
        let mac_model: OmpAvailableModel = serde_json::from_value(json!({
            "provider":"apple","id":"on-device","selector":"apple/on-device","name":"On device"
        })).unwrap();
        let cfg = EvaConfig::default();
        let work = |caps: &OmpCapabilities, omp_pending, omp_work_preset| {
            build(CatalogInput {
                cfg: &cfg, db: None, shared_providers: &[], managed_connections: &[], vendor_profiles: &[],
                default_harnesses: &json!({}),
                sign_in_options: &json!({"omp":{"installed":true},"claude":{"installed":true,"sign_in":"signed_out"}}),
                omp_caps: caps, omp_pending, omp_work_preset, unavailable_ids: &HashSet::new(),
                lane_reachability: None, freehand_turbo: false,
            })
        };
        // The Mac's built-in model is listed without any sign-in, but OMP does not start with it.
        let mut caps = OmpCapabilities { installed: true, models: vec![mac_model], ..Default::default() };
        let bundle = work(&caps, false, "");
        assert_eq!(bundle.active_summary.work.harness, "eva", "Claude Code is known to be signed out");
        let claude = bundle.catalog.iter().find(|i| i.id == "cli:claude").unwrap();
        assert_eq!(claude.detail, "Installed, but not signed in on this computer.");

        let chosen = work(&caps, false, "demo").active_summary.work;
        assert_eq!((chosen.harness.as_str(), chosen.ready), ("omp", false));
        let waiting = work(&OmpCapabilities::default(), true, "").active_summary.work;
        assert_eq!((waiting.harness.as_str(), waiting.model_label.as_str(), waiting.ready), ("omp", "Checking OMP models", false));

        caps.default_model = Some("apple/on-device".into());
        let ready = work(&caps, false, "").active_summary.work;
        assert_eq!((ready.harness.as_str(), ready.ready), ("omp", true));
    }

    #[test]
    fn address_place_separates_loopback_home_network_and_remote() {
        let cases = [
            // Loopback: this computer only
            ("http://127.0.0.1:8080/v1", AddressPlace::ThisComputer),
            ("http://127.0.0.2:8080/v1", AddressPlace::ThisComputer),
            ("http://localhost:11434/v1", AddressPlace::ThisComputer),
            ("http://LOCALHOST.:8080/v1", AddressPlace::ThisComputer),
            ("http://api.localhost:8080/v1", AddressPlace::ThisComputer),
            ("http://[::1]:8080/v1", AddressPlace::ThisComputer),
            ("http://[::ffff:127.0.0.1]:8080/v1", AddressPlace::ThisComputer),
            // Home network: local, but NOT "on this computer"
            ("http://10.0.0.5:8080/v1", AddressPlace::HomeNetwork),
            ("http://172.16.0.1:8080/v1", AddressPlace::HomeNetwork),
            ("http://172.31.255.254:8080/v1", AddressPlace::HomeNetwork),
            ("http://192.168.1.20:8080/v1", AddressPlace::HomeNetwork),
            ("http://169.254.1.2:8080/v1", AddressPlace::HomeNetwork),
            ("http://100.64.0.1:8080/v1", AddressPlace::HomeNetwork),
            ("http://100.127.255.254:8080/v1", AddressPlace::HomeNetwork),
            ("http://[fc00::1]:8080/v1", AddressPlace::HomeNetwork),
            ("http://[fd12:3456::1]:8080/v1", AddressPlace::HomeNetwork),
            ("http://[fe80::1]:8080/v1", AddressPlace::HomeNetwork),
            ("http://[::ffff:192.168.1.5]:8080/v1", AddressPlace::HomeNetwork),
            ("http://gpu-box.local:8080/v1", AddressPlace::HomeNetwork),
            ("http://gpu-box.internal:8080/v1", AddressPlace::HomeNetwork),
            // Remote: never local. A name without an ending, or with one of a router or a VPN, can
            // lead to any computer.
            ("http://gpu-box:8080/v1", AddressPlace::Remote),
            ("http://gpu-box.lan:8080/v1", AddressPlace::Remote),
            ("http://gpu-box.home.arpa:8080/v1", AddressPlace::Remote),
            ("https://gpu-box.ts.net/v1", AddressPlace::Remote),
            ("https://models.example.com/v1", AddressPlace::Remote),
            ("https://api.openai.com/v1", AddressPlace::Remote),
            ("https://localhost.example.com/v1", AddressPlace::Remote),
            ("https://box.local.example.com/v1", AddressPlace::Remote),
            ("http://192.0.2.10:8080/v1", AddressPlace::Remote),
            ("http://172.32.0.1:8080/v1", AddressPlace::Remote),
            ("http://100.63.255.255:8080/v1", AddressPlace::Remote),
            ("http://100.128.0.1:8080/v1", AddressPlace::Remote),
            ("http://[2001:db8::1]:8080/v1", AddressPlace::Remote),
            ("http://[fec0::1]:8080/v1", AddressPlace::Remote),
            ("http://0.0.0.0:8080/v1", AddressPlace::Remote),
            ("http://[::]:8080/v1", AddressPlace::Remote),
            ("http://.local/v1", AddressPlace::Remote),
            ("", AddressPlace::Remote),
            ("not a url", AddressPlace::Remote),
        ];
        for (url, expected) in cases {
            assert_eq!(address_place(url), expected, "{url}");
        }

        // Catalogue classification follows address_place.
        let lane = |url: &str| {
            let cfg: EvaConfig = toml::from_str(&format!(
                "[[lanes]]\nid = \"test\"\nlabel = \"Test\"\nkind = \"openai\"\nbase_url = \"{url}\"\nmodel = \"m\"\n"
            ))
            .unwrap();
            cfg.effective_lanes().into_iter().next().unwrap()
        };
        assert_eq!(classify_lane(&lane("http://127.0.0.1:8080/v1")).0, CATEGORY_LOCAL);
        assert_eq!(classify_lane(&lane("http://192.168.1.20:8080/v1")).0, CATEGORY_LOCAL);
        assert_eq!(classify_lane(&lane("http://gpu-box.internal:8080/v1")).0, CATEGORY_LOCAL);
        assert_eq!(classify_lane(&lane("https://gpu-box.ts.net/v1")).0, CATEGORY_CLOUD);
        assert_eq!(classify_lane(&lane("https://models.example.com/v1")).0, CATEGORY_CLOUD);
    }
}
