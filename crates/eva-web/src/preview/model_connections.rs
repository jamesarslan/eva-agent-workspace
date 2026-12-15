//! Metadata-only model accounts for the loopback preview. Never open a vault,
//! contact a server or launch an agent on behalf of a browser fixture.
use super::{json, PreviewState, Value};

const AGENTS: [&str; 4] = ["eva", "omp", "freehand", "pi"];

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
        let provider = if row["provider"] == "openrouter" {
            "OpenRouter"
        } else {
            "OpenAI-compatible"
        };
        let model = row["model"].as_str().unwrap_or_default();
        entries.push(json!({
            "id":account,"provider":provider,"model":model,"label":row["label"],
            "billing":format!("{provider} · {model}"), "ready":true, "managed":false,
            "reasoning_effort":row["reasoning_effort"], "shared":true, "preferred":preferred,
            "chat_agents":["harness","omp","pi"],"keyless":row["keyless"]
        }));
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
            presets.push(json!({
                "id":format!("eva:lane:{id}"),"name":format!("lane:{id}"),
                "harness":"eva","source":"shared_provider","label":row["label"],
                "provider":row["provider"],"model":model,"ready":true,
                "active":defaults["eva"]["connection_id"] == account
            }));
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
        "id":id, "label":"Studio Router","provider":"openrouter","model":"demo/coder",
        "preset_id":"openrouter/demo/coder:high", "reasoning_effort":"high", "enabled":true, "keyless":false
    }));
    choose(st, id, true);
    let mut out = json!({"ok":true});
    report(st, &mut out);
    out
}
