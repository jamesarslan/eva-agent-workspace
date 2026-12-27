//! Metadata-only model accounts for the loopback preview. Never open a vault,
//! contact a server or launch an agent on behalf of a browser fixture.
use super::{json, PreviewState, Value};

const AGENTS: [&str; 4] = ["eva", "omp", "freehand", "pi"];

pub(super) const HOSTED_APIS: [(&str, &str, &str); 6] = [
    ("openai_api", "OpenAI", "https://api.openai.com/v1"),
    ("anthropic", "Anthropic", "https://api.anthropic.com/v1"),
    ("gemini", "Google Gemini", "https://generativelanguage.googleapis.com/v1beta/openai"),
    ("groq", "Groq", "https://api.groq.com/openai/v1"),
    ("mistral", "Mistral", "https://api.mistral.ai/v1"),
    ("together", "Together", "https://api.together.ai/v1"),
];

pub(super) fn provider_name(row: &Value) -> &'static str {
    if row["provider"] == "eva_local" {
        "Eva local"
    } else if row["provider"] == "openrouter" {
        "OpenRouter"
    } else if row["base_url"] == "https://api.deepseek.com/v1" {
        "DeepSeek"
    } else if row["base_url"] == "https://api.x.ai/v1" {
        "xAI"
    } else {
        HOSTED_APIS
            .iter()
            .find(|(_, _, url)| row["base_url"] == *url)
            .map_or("OpenAI-compatible", |(_, name, _)| *name)
    }
}

/// Only four public settings and, for compatible services, a preset ID.
/// Reject extra fields including keys, sign-in codes and custom addresses.
pub(super) fn example(
    st: &mut PreviewState,
    input: &Value,
    router_example: bool,
) -> (&'static str, Value) {
    let kind = if router_example {
        "openrouter"
    } else {
        input["provider"].as_str().unwrap_or_default()
    };
    save_example(st, input, kind, router_example, None)
}

pub(super) fn add_model(
    st: &mut PreviewState,
    account_id: &str,
    input: &Value,
) -> (&'static str, Value) {
    let Some(account) = st.shared_providers.iter().find(|p| p["id"] == account_id) else {
        return (
            "404 Not Found",
            json!({"code":"not_found","error":"Account not found."}),
        );
    };
    if !can_add_model(account) {
        return (
            "409 Conflict",
            json!({"code":"account_unavailable","error":"Choose a saved API account."}),
        );
    }
    let free = |model: &Value| {
        model.as_str().is_some_and(|id| {
            let id = id.trim();
            id == "openrouter/free" || id.ends_with(":free")
        })
    };
    if account["service"] == "openrouter" && free(&account["model"]) && !free(&input["model"]) {
        return (
            "400 Bad Request",
            json!({"code":"bad_request","error":"Use openrouter/free or a model ID ending in :free."}),
        );
    }
    let kind = account["service"].as_str().unwrap_or_default().to_owned();
    let label = account["label"].clone();
    save_example(st, input, &kind, false, Some((account_id, label)))
}

pub(super) fn can_add_model(row: &Value) -> bool {
    row["enabled"] == true && row["service"].is_string() && row["account_id"].is_null()
        && row["provider"] != "eva_local"
}

pub(super) fn is_free_model(model: &str) -> bool {
    let trimmed = model.trim();
    trimmed == "openrouter/free" || trimmed.ends_with(":free")
}

pub(super) fn category_meta(row: &Value) -> (&'static str, &'static str, &'static str) {
    if row["keyless"] == true || row["provider"] == "eva_local" {
        ("local", "Local", "local_server")
    } else if row["provider"] == "openrouter" {
        ("federated_api", "OpenRouter", "federated_oauth")
    } else {
        ("federated_api", provider_name(row), "api_account")
    }
}

/// The levels a saved account can be given, as in `eva_router::account_effort_levels`.
pub(super) fn effort_choices(service: &str) -> &'static [&'static str] {
    match service {
        "openrouter" | "openai_compat" => &["low", "medium", "high", "xhigh", "max"],
        "xai" => &["low", "medium", "high", "xhigh"],
        "deepseek" => &["low", "high", "max"],
        _ => &[],
    }
}

fn effort_unavailable() -> (&'static str, Value) {
    (
        "400 Bad Request",
        json!({"code":"effort_unavailable",
            "error":"This service does not take that reasoning effort. Choose Auto or another level."}),
    )
}

fn takes_effort(service: &str, effort: &str) -> bool {
    effort == "auto" || effort_choices(service).contains(&effort)
}

fn service(row: &Value) -> &str {
    if row["provider"] == "openrouter" { "openrouter" } else { row["service"].as_str().unwrap_or_default() }
}

pub(super) fn effort_choices_for(row: &Value) -> &'static [&'static str] {
    effort_choices(service(row))
}

/// The levels one message can ask for. Eva does not know what a person's own server takes.
pub(super) fn thinking_levels_for(row: &Value) -> &'static [&'static str] {
    match service(row) {
        "openai_compat" => &[],
        known => effort_choices(known),
    }
}

pub(super) fn update_model(
    st: &mut PreviewState,
    id: &str,
    input: &Value,
) -> (&'static str, Value) {
    let invalid = (
        "400 Bad Request",
        json!({"code":"bad_request","error":"Use a valid model ID and reasoning effort."}),
    );
    let Some(idx) = st.shared_providers.iter().position(|p| p["id"] == id) else {
        return (
            "404 Not Found",
            json!({"code":"not_found","error":"Account not found."}),
        );
    };
    let Value::Object(fields) = input else {
        return invalid;
    };
    let current = st.shared_providers[idx].clone();
    if current["managed"] == true {
        return (
            "409 Conflict",
            json!({"code":"managed_free_only","error":"Managed free accounts stay on free models."}),
        );
    }
    let kind = current["service"].as_str().unwrap_or("openrouter");
    let model = fields
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_else(|| current["model"].as_str().unwrap_or_default())
        .trim()
        .to_owned();
    let effort = fields
        .get("reasoning_effort")
        .and_then(Value::as_str)
        .unwrap_or_else(|| current["reasoning_effort"].as_str().unwrap_or("auto"))
        .trim()
        .to_ascii_lowercase();
    let label = fields
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| current["label"].as_str().unwrap_or_default())
        .to_owned();

    if model.is_empty()
        || super::agent_profiles::looks_private(&model)
        || !super::agent_profiles::name(&label)
        || model.len() > 192
        || !model.split('/').all(|segment| {
            segment.starts_with(|c: char| c.is_ascii_alphanumeric())
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
        })
        || (kind == "deepseek" && !matches!(model.as_str(), "deepseek-flash" | "deepseek-v4-pro"))
    {
        return invalid;
    }
    if !takes_effort(kind, &effort) {
        return effort_unavailable();
    }

    let folded = label.to_lowercase();
    if st.shared_providers.iter().enumerate().any(|(i, p)| {
        i != idx
            && p["label"]
                .as_str()
                .is_some_and(|s| s.to_lowercase() == folded)
    }) {
        return (
            "409 Conflict",
            json!({"code":"duplicate_label","error":"Choose another account name."}),
        );
    }

    let parent_id = current["account_id"].as_str().unwrap_or(id);
    if st.shared_providers.iter().enumerate().any(|(i, p)| {
        i != idx
            && (p["id"] == parent_id || p["account_id"] == parent_id)
            && p["model"] == model
            && p["reasoning_effort"] == effort
    }) {
        return (
            "409 Conflict",
            json!({"code":"duplicate_model","error":"This model and effort are already saved on this account."}),
        );
    }

    if current["account_id"].is_null()
        && current["provider"] == "openrouter"
        && is_free_model(&model)
        && st.shared_providers.iter().any(|child| {
            child["account_id"] == id
                && !is_free_model(child["model"].as_str().unwrap_or_default())
        })
    {
        return (
            "409 Conflict",
            json!({"code":"paid_models_attached","error":"Remove attached paid models before switching this account to a free model."}),
        );
    }

    let bare = model.strip_prefix("openrouter/").unwrap_or(&model);
    let preset_id = if kind != "openrouter" {
        model.clone()
    } else if effort == "auto" {
        format!("openrouter/{bare}")
    } else {
        format!("openrouter/{bare}:{effort}")
    };

    st.shared_providers[idx]["label"] = json!(label);
    st.shared_providers[idx]["model"] = json!(model);
    st.shared_providers[idx]["reasoning_effort"] = json!(effort);
    st.shared_providers[idx]["preset_id"] = json!(preset_id);

    let connection_id = format!("shared:{id}");
    if let Some(local) = st
        .harness_defaults
        .get_mut("local")
        .and_then(Value::as_object_mut)
    {
        for (_, entry) in local.iter_mut() {
            if entry["default_account_id"] == connection_id {
                entry["default_model"] = json!(preset_id);
            }
        }
    }

    let free_only = current["provider"] == "openrouter" && is_free_model(&model);
    (
        "200 OK",
        json!({
            "ok": true,
            "id": id,
            "connection_id": connection_id,
            "label": label,
            "provider": provider_name(&st.shared_providers[idx]),
            "model": model,
            "reasoning_effort": effort,
            "preset_id": preset_id,
            "free_only": free_only,
        }),
    )
}

fn save_example(
    st: &mut PreviewState,
    input: &Value,
    kind: &str,
    router_example: bool,
    account: Option<(&str, Value)>,
) -> (&'static str, Value) {
    let invalid = (
        "400 Bad Request",
        json!({"error":"Use an example name and model ID."}),
    );
    let Value::Object(fields) = input else {
        return invalid;
    };
    let (Some(label), Some(model), Some(effort)) = (
        fields.get("label").and_then(Value::as_str),
        fields.get("model").and_then(Value::as_str),
        fields.get("reasoning_effort").and_then(Value::as_str),
    ) else {
        return invalid;
    };
    let label = label.trim();
    let model = model.trim();
    let effort = effort.trim().to_ascii_lowercase();
    let effort = effort.as_str();
    let local_example = !router_example && account.is_none() && fields.len() == 8
        && input["set_default"] == false && input["apply_to_all_agents"] == false
        && effort == "auto" && match kind {
            "openai_compat" => input["keyless"] == true && input["base_url"] == "http://127.0.0.1:11434/v1"
                && matches!(model, "qwen2.5-coder:14b" | "llama3.2:3b"),
            "eva_local" => st.engine_server_running && input["keyless"] == false
                && input["base_url"] == format!("http://127.0.0.1:{}/v1", st.engine_port)
                && st.engine_server_model.as_deref() == Some(model),
            _ => false,
        };
    let default = if local_example || (account.is_some() && fields.len() == 3) {
        false
    } else if account.is_none() && fields.len() == 4 + usize::from(!router_example) {
        let Some(default) = input["set_default"].as_bool() else {
            return invalid;
        };
        default
    } else {
        return invalid;
    };
    let base = match kind {
        _ if local_example => input["base_url"].as_str(),
        "openrouter" | "openai_compat" => None,
        _ if !takes_effort(kind, effort) => return effort_unavailable(),
        "xai" => Some("https://api.x.ai/v1"),
        "deepseek" if matches!(model, "deepseek-flash" | "deepseek-v4-pro") => {
            Some("https://api.deepseek.com/v1")
        }
        _ => match HOSTED_APIS.iter().find(|(id, _, _)| *id == kind) {
            Some((_, _, url)) => Some(*url),
            None => return invalid,
        },
    };
    if super::agent_profiles::looks_private(model)
        || !super::agent_profiles::name(label)
        || model.len() > 192
        || !model.split('/').all(|segment| {
            segment.starts_with(|c: char| c.is_ascii_alphanumeric())
                && segment
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
        })
        || !matches!(effort, "auto" | "low" | "medium" | "high" | "xhigh" | "max")
    {
        return invalid;
    }
    let folded = label.to_lowercase();
    if st.shared_providers.iter().any(|p| {
        p["label"]
            .as_str()
            .is_some_and(|s| s.to_lowercase() == folded)
    }) {
        return (
            "409 Conflict",
            json!({"code":"duplicate_label","error":"Choose another example name."}),
        );
    }
    if let Some((account_id, _)) = &account {
        if st.shared_providers.iter().any(|row| {
            (row["id"] == *account_id || row["account_id"] == *account_id)
                && row["model"] == model
                && row["reasoning_effort"] == effort
        }) {
            return (
                "409 Conflict",
                json!({"code":"duplicate_model","error":"This model and effort are already saved."}),
            );
        }
    }
    let id = format!("example_{}", st.next_example_id);
    st.next_example_id += 1;
    let bare = model.strip_prefix("openrouter/").unwrap_or(model);
    let preset = if kind != "openrouter" {
        model.to_owned()
    } else if effort == "auto" {
        format!("openrouter/{bare}")
    } else {
        format!("openrouter/{bare}:{effort}")
    };
    let mut row = json!({
        "id":id, "label":label, "model":model, "preset_id":preset, "service":kind,
        "provider":if kind == "openrouter" || local_example {kind} else {"openai_compat"}, "base_url":base,
        "reasoning_effort":effort, "enabled":true, "keyless":kind == "openai_compat", "example":true
    });
    if let Some((account_id, account_label)) = account {
        row["account_id"] = json!(account_id);
        row["account_label"] = account_label;
        st.shared_providers.insert(0, row);
        return (
            "201 Created",
            json!({"ok":true,"id":id,"account_id":account_id,"label":label,"model":model,
                "reasoning_effort":effort,"preset_id":preset}),
        );
    }
    st.shared_providers.insert(0, row);
    if default {
        choose(st, &id, true);
    }
    (
        "201 Created",
        json!({"ok":true, "preview":true, "preset_id":preset,
            "id": if router_example {format!("shared:{id}")} else {id}}),
    )
}

pub(super) fn choose(st: &mut PreviewState, id: &str, apply: bool) {
    st.default_shared_provider = Some(id.to_owned());
    st.model_router_preferred_vendor = None;
    if !apply {
        return;
    }
    let Some(row) = st.shared_providers.iter().find(|row| row["id"] == id) else {
        return;
    };
    let local = st
        .harness_defaults
        .entry("local".into())
        .or_insert_with(|| json!({}));
    for agent in AGENTS {
        local[agent] = json!({
            "default_account_id": format!("shared:{id}"),
            "default_model": row["preset_id"],
            "default_preset": if agent == "eva" {format!("lane:{id}")} else {"default".to_owned()}
        });
    }
}

pub(super) fn clear_defaults(st: &mut PreviewState, removed: Option<&str>) {
    if removed.is_none() || st.default_shared_provider.as_deref() == removed {
        st.default_shared_provider = None;
    }
    if let Some(local) = st
        .harness_defaults
        .get_mut("local")
        .and_then(Value::as_object_mut)
    {
        local.retain(|_, entry| {
            let Some(id) = entry["default_account_id"]
                .as_str()
                .and_then(|s| s.strip_prefix("shared:"))
            else {
                return true;
            };
            removed.is_some_and(|target| target != id)
        });
    }
}

pub(super) fn report(st: &PreviewState, out: &mut Value) {
    super::agent_profiles::report(st, out);
    let omp_ready = st
        .pack_states
        .get("cloud-assistant")
        .and_then(|v| v["state"].as_str())
        == Some("ready");
    if omp_ready {
        out["omp_default_model"] = json!("anthropic/claude-sonnet-4");
        out["omp_default_thinking"] = json!("medium");
        out["omp_models"] = json!([
            { "provider": "anthropic", "id": "claude-sonnet-4", "model": "claude-sonnet-4", "selector": "anthropic/claude-sonnet-4", "name": "Claude Sonnet 4", "reasoning": true, "thinking": ["low", "medium", "high", "xhigh", "max"] },
            { "provider": "google", "id": "gemini-2.5-flash", "model": "gemini-2.5-flash", "selector": "google/gemini-2.5-flash", "name": "Gemini 2.5 Flash", "reasoning": true, "thinking": ["low", "medium", "high"] },
            { "provider": "openai", "id": "gpt-5", "model": "gpt-5", "selector": "openai/gpt-5", "name": "GPT-5", "reasoning": true, "thinking": ["low", "medium", "high", "xhigh", "max"] },
        ]);
    }
    // Preserve the original no-account scenario until the fixture is selected.
    if st.shared_providers.is_empty() {
        return;
    }
    let mut entries = Vec::new();
    let mut defaults = json!({});
    for row in &st.shared_providers {
        let id = row["id"].as_str().unwrap_or_default();
        let account = format!("shared:{id}");
        let preferred = st.default_shared_provider.as_deref() == Some(id);
        let provider = provider_name(row);
        let model = row["model"].as_str().unwrap_or_default();
        let (category, category_label, auth_source) = category_meta(row);
        let free_only = row["provider"] == "openrouter" && is_free_model(model);
        let levels = thinking_levels_for(row);
        let mut entry = json!({
            "id":account,"provider":provider,"model":model,"label":row["label"],
            "billing":format!("{provider} · {model}"), "ready":true, "managed":false,
            "reasoning_effort":row["reasoning_effort"], "shared":true, "preferred":preferred,
            "example":row["example"] == true,
            "category":category, "category_label":category_label, "auth_source":auth_source,
            "local": category == "local",
            "can_change_model": row["account_id"].is_null(),
            "free_only": free_only,
            "thinking_levels": levels,
            "default_thinking": row["reasoning_effort"],
            "chat_agents":["harness","omp","pi"],"keyless":row["keyless"]
        });
        if row["account_id"].is_string() {
            entry["account_id"] = row["account_id"].clone();
            entry["account_label"] = row["account_label"].clone();
        }
        entries.push(entry);
        for agent in AGENTS {
            let entry = st
                .harness_defaults
                .get("local")
                .and_then(|local| local.get(agent));
            let selected = entry.map_or(preferred, |e| e["default_account_id"] == account);
            if selected {
                defaults[agent] = json!({
                    "connection_id":account,"model_connection":if agent=="eva" {""} else {&account},
                    "preset":if agent=="eva" {format!("lane:{id}")} else {"default".into()},
                    "model":model,"label":row["label"], "reasoning_effort":row["reasoning_effort"]
                });
            } else if let Some(e) =
                entry.filter(|e| e["default_account_id"].as_str().unwrap_or("").is_empty())
            {
                defaults[agent] =
                    json!({"connection_id":"","model_connection":"","preset":e["default_preset"]});
            }
        }
        if let Some(presets) = out["presets"].as_array_mut() {
            let mut preset = json!({
                "id":format!("eva:lane:{id}"),"name":format!("lane:{id}"),
                "harness":"eva","source":"shared_provider","label":row["label"],
                "provider":row["provider"],"model":model,"ready":true,
                "active":defaults["eva"]["connection_id"] == account
            });
            if row["account_id"].is_string() {
                preset["account_id"] = row["account_id"].clone();
                preset["account_label"] = row["account_label"].clone();
            }
            presets.push(preset);
        }
    }
    out["model_connections"] = json!(entries);
    out["default_harnesses"] = defaults;
    out["connection_support"] = json!({"omp":{"supported":true},"freehand":{"supported":true}});
}

pub(super) fn seed(st: &mut PreviewState) -> Value {
    let id = "studio-router";
    st.shared_providers.retain(|p| p["id"] != id);
    st.shared_providers.insert(0,json!({
        "id":id, "label":"Studio Router","provider":"openrouter","service":"openrouter","model":"demo/coder",
        "preset_id":"openrouter/demo/coder:high", "reasoning_effort":"high", "enabled":true, "keyless":false
    }));
    choose(st, id, true);
    let mut out = json!({"ok":true});
    report(st, &mut out);
    out
}
