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
    pub omp_work_preset: &'a str,
    pub unavailable_ids: &'a HashSet<String>,
    pub lane_reachability: Option<&'a HashMap<String, bool>>,
    pub freehand_turbo: bool,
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
        _ => "Agent",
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
    } else if matches!(
        key.as_str(),
        "ollama" | "lm-studio" | "lmstudio" | "llama.cpp" | "llamacpp" | "vllm" | "local"
    ) || key.starts_with("local-")
        || key.starts_with("local_")
    {
        (CATEGORY_LOCAL, "Local", AUTH_LOCAL_SERVER)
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

pub(crate) fn shared_provider_thinking_levels(rec: &SharedProviderRecord) -> Vec<String> {
    let base = rec.api_base();
    if rec.provider == "openrouter" {
        ["low", "medium", "high", "xhigh", "max"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    } else if base == "https://api.deepseek.com/v1" {
        ["low", "high", "max"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    } else if base == "https://api.x.ai/v1" {
        ["low", "medium", "high", "xhigh"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    } else if matches!(
        base.as_str(),
        "https://api.openai.com/v1"
            | "https://api.groq.com/openai/v1"
            | "https://api.mistral.ai/v1"
            | "https://api.together.ai/v1"
    ) {
        Vec::new()
    } else {
        ["low", "medium", "high", "xhigh", "max"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
}

fn url_is_loopback(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    matches!(
        parsed.host_str(),
        Some("127.0.0.1" | "localhost" | "::1" | "[::1]")
    )
}

pub(crate) fn classify_lane(
    lane: &eva_router::Lane,
) -> (&'static str, &'static str, &'static str, &'static str, String) {
    match &lane.kind {
        eva_router::LaneKind::Vertex { model, .. } => (
            CATEGORY_CLOUD,
            "Vertex AI",
            AUTH_GOOGLE_ADC,
            "Google Vertex",
            model.clone(),
        ),
        eva_router::LaneKind::OpenAi {
            base_url, model, ..
        } => {
            if url_is_loopback(base_url) {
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
                    "OpenAI-compatible",
                    model.clone(),
                )
            }
        }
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
    match &lane.kind {
        eva_router::LaneKind::Vertex { .. } | eva_router::LaneKind::OpenAi { .. } => {
            ["low", "medium", "high", "xhigh", "max"]
                .into_iter()
                .map(str::to_owned)
                .collect()
        }
        eva_router::LaneKind::Cli { .. } => Vec::new(),
    }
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
    // Saved Google models are available to pick but aren't automatic fallbacks.
    let google = input.db.map(|db| crate::vertex_accounts::choices(input.cfg, db)).unwrap_or_default();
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
        if !lane.enabled {
            return false;
        }
        if google.iter().any(|g| g.id == lane.id) {
            return true;
        }
        if let Some(map) = input.lane_reachability {
            return map.get(&lane.id).copied().unwrap_or(false);
        }
        ready_lane_ids.contains(&lane.id)
    };

    // 1. Build fallback_order from non-CLI effective lanes (excluding duplicated shared providers).
    let mut fallback_order = Vec::new();
    let mut first_enabled_seen = false;
    for lane in &effective_lanes {
        if matches!(lane.kind, eva_router::LaneKind::Cli { .. })
            || shared_ids.contains(lane.id.as_str())
        {
            continue;
        }
        let (cat, _cat_label, _auth, prov_label, model) = classify_lane(lane);
        let ready = lane_is_ready(lane);
        let is_first = if lane.enabled && !first_enabled_seen {
            first_enabled_seen = true;
            true
        } else {
            false
        };
        fallback_order.push(FallbackLaneSummary {
            id: lane.id.clone(),
            label: lane.display_label(&lane.id).to_string(),
            category: cat.to_string(),
            provider: prov_label.to_string(),
            model,
            thinking_level: normalize_thinking(&lane.limits.thinking_level),
            on: lane.enabled,
            ready,
            is_first,
        });
    }

    let (omp_default_model, omp_default_thinking) = resolve_omp_default(input.omp_caps);
    let omp_installed = input.omp_caps.installed
        || input.sign_in_options["omp"]["installed"].as_bool() == Some(true);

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
                format!("{} · {}", sp.label, short_model_label(&sp.model)),
                normalize_thinking(&sp.reasoning_effort),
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

    let resolve_native_lane = |pinned_preset: Option<&str>| -> Option<&eva_router::Lane> {
        let non_cli = effective_lanes.iter().filter(|l| {
            l.enabled
                && !matches!(l.kind, eva_router::LaneKind::Cli { .. })
                && !shared_ids.contains(l.id.as_str())
        });
        if let Some(lane_id) = pinned_preset.and_then(|p| p.strip_prefix("lane:")) {
            return non_cli.chain(&google).find(|l| l.id == lane_id);
        }
        non_cli
            .clone()
            .find(|l| lane_is_ready(l))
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
                format!("{label} · {}", short_model_label(&model))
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
        if let Some(ref selector) = omp_default_model {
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
                thinking_level: omp_default_thinking.clone().unwrap_or_default(),
                account_id: String::new(),
                preset: "default".into(),
                ready: omp_installed,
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
                model_label: "OMP default".into(),
                thinking_level: omp_default_thinking.clone().unwrap_or_default(),
                account_id: String::new(),
                preset: "default".into(),
                ready: omp_installed,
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
                    eva_router::LaneKind::Cli { .. } => "cli".into(),
                },
                provider_label: prov_label.into(),
                model: model.clone(),
                model_label: short_model_label(&model),
                thinking_level: normalize_thinking(&lane.limits.thinking_level),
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
    let claude_installed = input.sign_in_options["claude"]["installed"].as_bool() == Some(true);
    let codex_installed = input.sign_in_options["codex"]["installed"].as_bool() == Some(true);

    let work_harness = if omp_installed {
        "omp"
    } else if eva_has_native && chat_engine_enum == ChatEngine::Harness {
        "eva"
    } else if claude_installed {
        "claude"
    } else if codex_installed {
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

    let active_work = if work_harness == "omp" && !input.omp_work_preset.trim().is_empty() {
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
                ready: omp_installed && input.omp_caps.preset_model(p).is_ok(),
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
                ready: omp_installed,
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
                ready: omp_installed,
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
                format!("{label} · {}", short_model_label(&model))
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
                ready: omp_installed,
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
                model_label: "OMP default".into(),
                thinking_level: omp_default_thinking.clone().unwrap_or_default(),
                account_id: String::new(),
                preset: "default".into(),
                ready: omp_installed,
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
                    eva_router::LaneKind::Cli { .. } => "cli".into(),
                },
                provider_label: prov_label.into(),
                model: model.clone(),
                model_label: short_model_label(&model),
                thinking_level: normalize_thinking(&lane.limits.thinking_level),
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
            ready: omp_installed,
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
                format!("{label} · {}", short_model_label(model))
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
            detail: "Installed CLI using its existing sign-in on this computer.".into(),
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
            model_label: format!("{} · {}", sp.label, short_model_label(&sp.model)),
            selector: conn_id.clone(),
            connection_id: conn_id,
            account_id: sp.account_id.clone().unwrap_or_else(|| sp.id.clone()),
            reasoning: !thinking_levels.is_empty(),
            thinking_levels,
            default_thinking: normalize_thinking(&sp.reasoning_effort),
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
    for lane in effective_lanes.iter().chain(&google) {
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
                format!("{label} · {}", short_model_label(&model))
            },
            selector,
            connection_id: String::new(),
            account_id: String::new(),
            reasoning: !thinking_levels.is_empty(),
            thinking_levels,
            default_thinking: normalize_thinking(&lane.limits.thinking_level),
            ready,
            can_use_in_chat: lane.enabled,
            can_use_in_work: lane.enabled,
            can_change_model: false,
            free_only: cat == CATEGORY_FEDERATED && is_free_model(&model),
            detail: if !lane.enabled {
                "Disabled in model order.".into()
            } else if auth == AUTH_GOOGLE_ADC {
                "Google Vertex AI lane using host ADC.".into()
            } else if cat == CATEGORY_LOCAL {
                "Local model server lane.".into()
            } else {
                "Configured Eva Native model lane.".into()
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

    CatalogBundle {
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
            "freehand": { "installed": false }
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
}
