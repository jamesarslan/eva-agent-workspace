//! Memory-only rehearsal. The preview has no installed tools, identity,
//! sign-in codes, browser callbacks, account files or provider requests.
use super::{json, model_connections, PreviewScenario, PreviewState, Value};

const AGENTS: [&str; 5] = ["codex", "omp", "pi", "claude", "freehand"];
const PI_PROVIDERS: [&str; 3] = ["openai-codex", "xai", "kimi-coding"];
const MODELS: [&str; 2] = ["demo-small", "demo-large"];

pub(super) struct Profiles {
    installed: bool,
    rows: Vec<Value>,
    next: u64,
}

impl Profiles {
    pub(super) fn new(scenario: PreviewScenario) -> Self {
        Self {
            installed: matches!(
                scenario,
                PreviewScenario::Default | PreviewScenario::AllDone
            ),
            rows: Vec::new(),
            next: 1,
        }
    }

    pub(super) fn pi_ready(&self) -> bool {
        self.rows
            .iter()
            .any(|row| row["agent"] == "pi" && row["ready"] == true && row["model"] != "")
    }
}

pub(super) fn rows(st: &PreviewState) -> Vec<Value> {
    let mut rows = st.agent_profiles.rows.clone();
    for row in &mut rows {
        row["preferred"] = json!(st.model_router_preferred_vendor.as_deref() == row["id"].as_str());
        row["chat_allowed"] = json!(
            row["ready"] == true
                && match row["agent"].as_str() {
                    Some("freehand") => st.work_level == "turbo",
                    Some("pi") => row["model"] != "",
                    _ => true,
                }
        );
    }
    rows
}

pub(super) fn report(st: &PreviewState, out: &mut Value) {
    // Keep an untouched preview free of fake accounts. The empty list still
    // tells the owner that they can try the account picker.
    if out.get("presets").is_none() {
        out["sign_in_preview"] = json!(true);
        let installed = st.agent_profiles.installed;
        for id in AGENTS {
            out["agent_sign_in"][id] = json!({
                "installed": installed,
                "host_browser": installed && matches!(id, "omp" | "claude" | "freehand"),
            });
        }
        out["agent_sign_in"]["pi"]["providers"] = json!(PI_PROVIDERS);
    }
    if out.get("presets").is_none() || !st.agent_profiles.rows.is_empty() {
        out["vendor_profiles"] = json!(rows(st));
    }
}

pub(super) fn looks_private(value: &str) -> bool {
    value.to_ascii_lowercase().split([' ', '/']).any(|s| {
        [
            "sk-",
            "ghp_",
            "github_pat_",
            "gho_",
            "ghs_",
            "xoxb-",
            "xoxp-",
            "lin_api_",
            "akia",
            "bearer",
            "aiza",
            "ya29.",
            "glpat-",
            "gsk_",
        ]
        .iter()
        .any(|p| s.starts_with(p))
            || (s.starts_with("xai-") && s.len() > 24)
    })
}

pub(super) fn name(value: &str) -> bool {
    (1..=48).contains(&value.chars().count())
        && !looks_private(value)
        && value.chars().any(char::is_alphanumeric)
        && value
            .chars()
            .all(|c| c.is_alphanumeric() || " _.'’()·-".contains(c))
}

pub(super) fn update(st: &mut PreviewState, body: &[u8]) -> (&'static str, Value) {
    let invalid = (
        "400 Bad Request",
        json!({"error":"Choose a sample profile."}),
    );
    let Ok(input) = serde_json::from_slice::<Value>(body) else {
        return invalid;
    };
    let text = |k: &str| input[k].as_str().unwrap_or_default();
    let action = text("action");
    let id = text("id");
    if input.get("provider").is_some()
        && (action != "add" || text("agent") != "pi" || !PI_PROVIDERS.contains(&text("provider")))
    {
        return invalid;
    }
    if action == "add" {
        let agent = text("agent");
        let label = text("label").trim();
        let existing = input["existing"] == true;
        let profiles = &mut st.agent_profiles;
        if !AGENTS.contains(&agent)
            || !name(label)
            || (agent == "pi" && (existing || input.get("profile").is_some()))
            || profiles.rows.len() >= 64
        {
            return invalid;
        }
        let id = format!("vp_{:032x}", profiles.next);
        let mut row = json!({
            "id":id, "label":label, "agent":agent, "existing":existing, "billing":"Preview only",
            "ready":false, "in_use":false, "installed":profiles.installed, "model":"",
            "state": if profiles.installed {"saved"} else {"missing"},
            "can_open_browser": !existing && profiles.installed && matches!(agent, "omp" | "claude" | "freehand")
        });
        if agent == "omp" {
            let profile = text("profile");
            row["profile"] = if !existing {
                json!(format!("eva-{}", &id[3..]))
            } else if profile.is_empty() {
                json!("default")
            } else if profile.len() <= 64
                && profile
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
            {
                json!(profile)
            } else {
                return invalid;
            };
        } else if agent == "pi" {
            row["provider"] = json!(input["provider"].as_str().unwrap_or("openai-codex"));
            row["can_sign_in"] = json!(profiles.installed);
        }
        for other in &profiles.rows {
            if other["label"]
                .as_str()
                .is_some_and(|v| v.to_lowercase() == label.to_lowercase())
            {
                return ("409 Conflict", json!({"code":"agent_profile_name_taken"}));
            }
            if existing
                && other["existing"] == true
                && other["agent"] == agent
                && other["profile"] == row["profile"]
            {
                return (
                    "409 Conflict",
                    json!({"code":"agent_profile_already_linked"}),
                );
            }
        }
        profiles.next += 1;
        profiles.rows.push(row.clone());
        return ("200 OK", json!({"profile":row}));
    }
    let Some(offset) = st
        .agent_profiles
        .rows
        .iter()
        .position(|row| row["id"] == id)
    else {
        return invalid;
    };
    let row = &st.agent_profiles.rows[offset];
    match action {
        "remove" => {
            st.agent_profiles.rows.remove(offset);
            if st.model_router_preferred_vendor.as_deref() == Some(id) {
                st.model_router_preferred_vendor = None;
            }
            return ("200 OK", json!({"removed":true}));
        }
        "preview_sign_in"
            if row["installed"] == true && row["existing"] == false && row["ready"] == false =>
        {
            let row = &mut st.agent_profiles.rows[offset];
            row["state"] = json!("ready");
            row["ready"] = json!(true);
            row["can_sign_in"] = json!(false);
            row["can_open_browser"] = json!(false);
        }
        "check" => {
            if row["existing"] == true && row["installed"] == true {
                let row = &mut st.agent_profiles.rows[offset];
                row["state"] = json!("ready");
                row["ready"] = json!(true);
            }
        }
        "prefer" if input["enabled"] == true && rows(st)[offset]["chat_allowed"] == true => {
            model_connections::clear_defaults(st, None);
            st.model_router_preferred_vendor = Some(id.to_owned());
        }
        "prefer"
            if input["enabled"] == false
                && st.model_router_preferred_vendor.as_deref() == Some(id) =>
        {
            st.model_router_preferred_vendor = None;
        }
        "models" | "set_model"
            if row["ready"] == true && matches!(row["agent"].as_str(), Some("codex" | "pi")) =>
        {
            if action == "models" {
                return ("200 OK", json!({"models":MODELS}));
            }
            let model = text("model");
            if !(MODELS.contains(&model) || model.is_empty() && row["agent"] == "codex") {
                return invalid;
            }
            st.agent_profiles.rows[offset]["model"] = json!(model);
        }
        _ => return invalid,
    }
    ("200 OK", json!({"profile":rows(st)[offset]}))
}
