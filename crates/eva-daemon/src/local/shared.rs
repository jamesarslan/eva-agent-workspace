//! A saved API connection has one identity, even when two accounts use the
//! same model. Lookup and selection use that identity, never a model name.
use super::*;
use crate::agent_profiles::lent;
use eva_local::LocalError;
use eva_plugins::Vault;

pub(super) const SHARED_HARNESSES: &[&str] = &["eva", "omp", "freehand", "pi"];

// Managed OpenRouter connections stay in their original vault slots.
// Under EVA_NO_FIXED_PATHS=1 both eva and eva-d share <data_dir>/run/test-vault.json.
pub(super) fn provider_vault(db: &EvaDb, managed: bool) -> Box<dyn Vault> {
    #[cfg(test)]
    if !eva_plugins::HostVault::is_scratch() {
        let _ = managed;
        return Box::new(eva_plugins::FileVault::in_dir(db.data_dir()));
    }
    if managed {
        Box::new(eva_plugins::HostVault::open(db.data_dir()))
    } else {
        Box::new(eva_plugins::ChainedVault::for_dir(db.data_dir()))
    }
}

pub(super) fn valid_model(model: &str) -> bool {
    (1..=192).contains(&model.len())
        && model.as_bytes()[0].is_ascii_alphanumeric()
        && !model.to_ascii_lowercase().starts_with("sk-")
        && !model.contains("//")
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:/".contains(&b))
}

fn valid_endpoint(base: &str, keyless: bool) -> bool {
    let Ok(url) = url::Url::parse(base) else {
        return false;
    };
    let local = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    url.host_str().is_some()
        && (!keyless || local)
        && (url.scheme() == "https" || (local && url.scheme() == "http"))
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
}

impl SharedProviderRecord {
    pub(crate) fn eva_local(&self) -> bool {
        self.provider == "eva_local"
    }

    pub(crate) fn address_place(&self) -> crate::model_catalog::AddressPlace {
        if self.eva_local() {
            crate::model_catalog::AddressPlace::ThisComputer
        } else if self.provider == "openai_compat" {
            crate::model_catalog::address_place(&self.base_url)
        } else {
            crate::model_catalog::AddressPlace::Remote
        }
    }

    pub(crate) fn local_server(&self) -> bool {
        self.address_place().is_local()
    }

    pub(crate) fn resolve_key(&self, db: &EvaDb) -> Option<String> {
        if self.eva_local() {
            eva_engines::serve::managed_model_key(
                &eva_engines::RealHost::new(), &db.data_dir(), &self.base_url, &self.model,
            )
        } else if self.keyless {
            Some(String::new())
        } else if let Some(variable) = self.key_variable() {
            crate::config::load_secret(variable)
        } else {
            resolve_shared_provider_key(db, &self.vault_slot)
        }
    }

    pub(crate) fn connection_id(&self) -> String {
        if self.vault_slot.starts_with("model-connection:") {
            self.id.clone()
        } else {
            format!("shared:{}", self.id)
        }
    }

    /// Whether a model with this ID is this one. A chat calls it by its connection, Work by its lane.
    pub(crate) fn is_called(&self, id: &str) -> bool {
        id == self.id || id == self.connection_id()
    }

    pub(crate) fn stored_slot_valid(&self) -> bool {
        if self.eva_local() {
            !self.keyless && self.vault_slot.is_empty() && self.account_id.is_none()
        } else if self.keyless {
            self.vault_slot.is_empty()
        } else if self.key_variable().is_some() {
            true
        } else {
            self.vault_slot == format!("lane:{}", self.account_id.as_ref().unwrap_or(&self.id))
        }
    }

    pub(crate) fn api_base(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if let Some(base) = base.strip_suffix("/chat/completions") {
            base.into()
        } else if base.ends_with("/v1") || HOSTED_APIS.iter().any(|(_, _, url)| *url == base) {
            base.into()
        } else {
            format!("{base}/v1")
        }
    }

    /// The levels this account can be given in Models. Empty when its service has only automatic
    /// effort in Eva.
    pub(crate) fn effort_choices(&self) -> Vec<&'static str> {
        let base = self.api_base();
        if self.on_own_server() {
            crate::server_effort::savable(&base, &self.model)
        } else {
            eva_turns::service_levels(&base, &self.model)
        }
    }

    /// A level for a person's own server is saved even when the server does not take it now: another
    /// model may run there tomorrow, and a turn uses the nearest level.
    pub(in crate::local) fn takes_effort(&self, effort: &str) -> bool {
        matches!(effort, "" | "auto")
            || eva_router::account_effort_levels(&self.api_base()).contains(&effort)
            || self.effort_choices().contains(&effort)
            || (effort == crate::server_effort::MODELS_OWN && self.on_own_server())
    }

    pub(crate) fn on_own_server(&self) -> bool {
        eva_router::is_own_server(&self.api_base())
    }

    /// The saved level as a lane carries it. `auto` is what a form saves that nobody touched, so it
    /// means that nothing was chosen.
    pub(crate) fn lane_effort(&self) -> &str {
        Some(self.reasoning_effort.trim()).filter(|level| !level.eq_ignore_ascii_case("auto")).unwrap_or_default()
    }

    /// Requests carry the saved level, or the nearest one the service takes. Reading it this way
    /// keeps every list and every request the same.
    fn with_sent_effort(mut self) -> Self {
        if let Some(effort) = eva_router::openai_effort(&self.api_base(), &self.reasoning_effort) {
            self.reasoning_effort = effort;
        }
        self
    }

    /// The level for a request of another program than Eva Native: the saved one, or the nearest that
    /// the model has. A person's own server gets the saved one.
    pub(crate) fn sent_effort(&self) -> Option<String> {
        let saved = Some(self.reasoning_effort.trim()).filter(|level| !matches!(*level, "" | "auto" | "default"))?;
        let sent = if self.on_own_server() { saved } else { eva_turns::service_effort(&self.api_base(), &self.model, saved) };
        (!sent.is_empty()).then(|| sent.to_string())
    }

    pub(crate) fn supported(&self) -> bool {
        self.enabled
            && valid_model(&self.model)
            && matches!(
                self.reasoning_effort.as_str(),
                "" | "auto" | "default" | "low" | "medium" | "high" | "xhigh" | "max"
            )
            && match self.provider.as_str() {
                "openrouter" => {
                    !self.keyless && self.base_url == crate::model_connections::ENDPOINT
                }
                "openai_compat" => valid_endpoint(&self.base_url, self.keyless),
                "eva_local" => self.stored_slot_valid()
                    && self.base_url.strip_prefix("http://127.0.0.1:")
                        .and_then(|s| s.strip_suffix("/v1"))
                        .and_then(|s| s.parse::<u16>().ok())
                        .is_some_and(|p| p > 0 && self.base_url == format!("http://127.0.0.1:{p}/v1")),
                _ => false,
            }
    }

    pub(crate) fn provider_name(&self) -> &'static str {
        if self.eva_local() {
            "Eva local"
        } else if self.provider == "openrouter" {
            "OpenRouter"
        } else if self.base_url == super::DEEPSEEK_API_BASE {
            "DeepSeek"
        } else if self.base_url == super::XAI_API_BASE {
            "xAI"
        } else {
            let base = self.api_base();
            super::HOSTED_APIS
                .iter()
                .find(|(_, _, url)| *url == base)
                .map_or("OpenAI-compatible", |(_, name, _)| *name)
        }
    }

    pub(crate) fn label_with_model(&self) -> String {
        let effort = self.reasoning_effort.as_str();
        if matches!(effort, "" | "auto" | "default") {
            format!("{} · {}", self.label, self.model)
        } else {
            format!("{} · {} ({effort})", self.label, self.model)
        }
    }

    pub(super) fn defaults_for(&self, harness: &str) -> HarnessDefaultEntry {
        HarnessDefaultEntry {
            default_model: shared_provider_preset_id(self),
            default_preset: if harness == "eva" {
                format!("lane:{}", self.id)
            } else {
                "default".into()
            },
            default_account_id: self.connection_id(),
        }
    }
}

/// Include named OpenRouter API accounts in the same choices. Listing metadata
/// never opens the credential vault, copies a key or touches a vendor sign-in.
pub(crate) fn shareable_providers(db: &EvaDb) -> Vec<SharedProviderRecord> {
    let mut providers = list_shared_providers(db);
    providers.retain(SharedProviderRecord::stored_slot_valid);
    if let Ok(conn) = db.open_conn() {
        if let Ok(mut stmt) =
            conn.prepare("SELECT id,label FROM model_connections ORDER BY label COLLATE NOCASE")
        {
            if let Ok(rows) =
                stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            {
                for (id, label) in rows.flatten() {
                    if crate::model_connections::managed_id(&id) {
                        providers.push(SharedProviderRecord {
                            account_id: None,
                            vault_slot: format!("model-connection:{id}"),
                            id,
                            label,
                            enabled: true,
                            keyless: false,
                            provider: "openrouter".into(),
                            model: crate::model_connections::MODEL.into(),
                            base_url: crate::model_connections::ENDPOINT.into(),
                            reasoning_effort: String::new(),
                            created_at: String::new(),
                        });
                    }
                }
            }
        }
    }
    providers
}

mod env_keys;
pub(crate) use env_keys::missing_key_ids;
pub(super) use env_keys::{found as found_keys, is_set as key_is_set, reference as key_reference};
mod models;
pub(crate) use models::is_free_model;
pub(super) use models::{add_model, all, put_key, remove_models_of, remove_model, update_provider, MODELS_ATTACHED};
pub(super) use models::{prepare_model, append_models, AddError, ModelInput, effort_unavailable};
mod storage;
pub(crate) use storage::{clear_shared_default, unique_connection_name, new_openrouter_sign_in, save_reviewed_provider, DefaultsRevision};
pub(super) use storage::{begin_edit, check_preferred, conflict, prefer_lane, read_setting, remove_default, set_provider_default, unique_label, write_setting};

pub(crate) fn clear_provider_defaults(
    db: &EvaDb,
    target: Option<&SharedProviderRecord>,
    actor: &str,
) -> Result<(), LocalError> {
    let mut conn = db.open_conn().map_err(LocalError::Conflict)?;
    let tx = begin_edit(&mut conn)?;
    remove_default(&tx, target, actor)?;
    tx.commit().map_err(conflict)
}

fn resolve_default<'a>(
    providers: &'a [SharedProviderRecord],
    entry: Option<&HarnessDefaultEntry>,
    global: Option<&str>,
) -> Result<Option<&'a SharedProviderRecord>, String> {
    if let Some(entry) = entry {
        if !entry.default_account_id.is_empty() {
            return providers
                .iter()
                .find(|p| p.connection_id() == entry.default_account_id)
                .map(Some)
                .ok_or_else(|| entry.default_account_id.clone());
        }
        // An explicit choice of the agent's own preset overrides a global default.
        if entry.default_preset == "default" || entry.default_preset.starts_with("lane:") {
            return Ok(None);
        }
    }
    let Some(id) = global else { return Ok(None) };
    providers.iter().find(|p| p.id == id).map(Some).ok_or_else(|| {
        if crate::model_connections::managed_id(id) {
            id.to_owned()
        } else {
            format!("shared:{id}")
        }
    })
}

/// The API account that new chats of this agent start with, also when it cannot answer now or is gone.
pub(crate) fn chosen_provider_default(db: &EvaDb, harness: &str) -> Option<String> {
    let defaults = read_harness_defaults_map(db).ok()?;
    let entry = defaults.get("local").and_then(|m| m.get(harness));
    match resolve_default(&shareable_providers(db), entry, read_default_provider_id(db).as_deref()) {
        Ok(rec) => rec.map(|rec| rec.connection_id()),
        Err(id) => Some(id),
    }
}

pub(crate) fn provider_default(db: &EvaDb, harness: &str) -> Option<SharedProviderRecord> {
    checked_provider_default(db, harness).ok().flatten()
}

/// During dispatch, a vanished account is different from an intentional
/// choice to use the host's default sign-in.
pub(crate) fn checked_provider_default(
    db: &EvaDb,
    harness: &str,
) -> Result<Option<SharedProviderRecord>, &'static str> {
    const UNAVAILABLE: &str = "The default API account is unavailable. Review this agent in Models.";
    if !SHARED_HARNESSES.contains(&harness) {
        return Ok(None);
    }
    let defaults = read_harness_defaults_map(db).map_err(|_| UNAVAILABLE)?;
    let entry = defaults.get("local").and_then(|m| m.get(harness));
    if entry.and_then(|e| e.unsupported_freehand_choice(harness)).is_some() {
        return Err("Choose FreeHand default or a saved Work account in Models.");
    }
    let providers = shareable_providers(db);
    let rec = resolve_default(
        &providers,
        entry,
        read_default_provider_id(db).as_deref(),
    )
    .map_err(|_| UNAVAILABLE)?;
    if rec.is_some_and(|p| !p.supported() || !p.key_present()) {
        return Err(UNAVAILABLE);
    }
    Ok(rec.cloned())
}

pub(crate) fn default_harnesses(db: &EvaDb) -> Value {
    let providers = shareable_providers(db);
    let global = read_default_provider_id(db);
    let map = read_harness_defaults_map(db).unwrap_or_default();
    let mut out = json!({});
    for &harness in SHARED_HARNESSES {
        let entry = map.get("local").and_then(|m| m.get(harness));
        if let Some(old) = entry.and_then(|e| e.unsupported_freehand_choice(harness)) {
            out[harness] = json!({"preset":old, "connection_id":"", "model_connection":""});
            continue;
        }
        let rec = match resolve_default(&providers, entry, global.as_deref()) {
            Ok(rec) => rec,
            Err(id) => {
                // Preserve the missing choice in both pickers until replaced.
                let preset = if harness == "eva" {
                    format!("lane:{}", id.strip_prefix("shared:").unwrap_or(&id))
                } else {
                    "default".to_owned()
                };
                out[harness] = json!({"preset":preset, "connection_id":id,
                    "model_connection":if harness == "eva" { "" } else { id.as_str() }});
                continue;
            }
        };
        if let Some(rec) = rec {
            let defaults = rec.defaults_for(harness);
            out[harness] = json!({
                "preset": defaults.default_preset,
                "connection_id": defaults.default_account_id,
                "model_connection": if harness == "eva" { "" } else { defaults.default_account_id.as_str() },
                "model": rec.model, "label": rec.label, "reasoning_effort": rec.reasoning_effort
            });
        } else if let Some(entry) = entry {
            if entry.default_preset == "default" || entry.default_preset.starts_with("lane:") {
                out[harness] = json!({"preset": entry.default_preset, "model_connection":"", "connection_id":""});
            }
        }
    }
    out
}

/// Only a chosen default participates in automatic routing. Saved alternatives
/// and older duplicates in eva.toml must not become extra fallback destinations.
pub(crate) fn native_lanes(cfg: &EvaConfig, db: &EvaDb) -> Vec<eva_router::Lane> {
    if let Some(bridge) = db.chat_bridge() {
        return vec![bridge_lane(bridge)];
    }
    if let Some(sign_in) = db.chat_sign_in() {
        return sign_in.lane("").into_iter().collect();
    }
    if db.absent_account().is_some() {
        return Vec::new();
    }
    if !db.chat_agent_default() {
        match checked_provider_default(db, "eva") {
            Ok(Some(rec)) => return shared_provider_to_lane(db, &rec).into_iter().collect(),
            Ok(None) => {}
            Err(_) => return Vec::new(),
        }
    }
    native_agent_lanes(cfg, db)
}

/// Native presets can name only the file lanes shared with the standalone
/// runner. Skip mirrored accounts, ambiguous IDs and disabled models.
pub(crate) fn preset_lanes(cfg: &EvaConfig, db: &EvaDb) -> Vec<eva_router::Lane> {
    let Some(saved) = db.open_conn().ok().and_then(|conn| all(&conn).ok()) else {
        return Vec::new();
    };
    cfg.ready_lanes().into_iter().filter(|l| {
        crate::work_sessions::native_tool_lane(l)
            && !saved.iter().any(|p| p.id == l.id)
            && cfg.preset_eligible(&l.id)
            && match &l.kind {
                eva_router::LaneKind::Vertex { .. } => l.kind.can_ask_google(),
                eva_router::LaneKind::OpenAi { base_url, .. } => !base_url.trim().is_empty(),
                eva_router::LaneKind::Codex { .. } => true,
                _ => false,
            }
    }).collect()
}

/// An explicit Native agent default has the same meaning after a handoff
/// to Work. It excludes shared API accounts, even if an old file mirrors one.
pub(crate) fn native_agent_lanes(cfg: &EvaConfig, db: &EvaDb) -> Vec<eva_router::Lane> {
    // Decide who is allowed to answer before removing lanes missing their
    // credentials. A configured model needing repair is not an empty setup.
    let mut lanes = cfg.effective_lanes();
    let Some(saved) = db.open_conn().ok().and_then(|conn| all(&conn).ok()) else {
        return Vec::new();
    };
    lanes.retain(|lane| !saved.iter().any(|p| p.id == lane.id));
    // Guarded follow-ups choose Agent default too. A native lane selected in
    // Models is part of that default. An API account needs its own route.
    let Ok(defaults) = read_harness_defaults_map(db) else {
        return Vec::new();
    };
    if let Some(id) = own_lane(&defaults) {
        if !lanes.iter().any(|l| l.id == id) && !cfg.lanes.iter().any(|l| l.id == id) {
            lanes.extend(crate::vertex_accounts::choices(cfg, db));
            lanes.extend(lent::lane(cfg, db, id));
        }
        lanes.retain(|l| l.enabled && l.id == id && !matches!(l.kind, eva_router::LaneKind::Cli { .. }));
        if lanes.len() > 1 {
            return Vec::new();
        }
    } else if saved.is_empty() && cfg.lanes.is_empty() && lanes.is_empty() {
        lanes.extend(lent::automatic(cfg, db));
    } else if cfg.only_first_answers(&lanes) {
        crate::stand_ins::only_first(&mut lanes);
    }
    let not_ready = cfg.lane_not_ready_reasons();
    lanes.retain(|l| !not_ready.contains_key(&l.id));
    lanes
}

/// The one lane that Eva Native starts with instead of the order.
fn own_lane(defaults: &HarnessDefaults) -> Option<&str> {
    let entry = defaults.get("local")?.get("eva")?;
    entry.default_preset.strip_prefix("lane:").filter(|_| entry.default_account_id.is_empty())
}

/// The same, read from the settings: a ChatGPT sign-in or a Google model that is not in the file.
pub(crate) fn native_lane_default(db: &EvaDb) -> Option<String> {
    read_harness_defaults_map(db).ok().as_ref().and_then(own_lane).map(str::to_owned)
}

fn normalize_native_thinking(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "default" | "auto" => Some(""),
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}

/// Resolve Eva Native lanes for an interactive Chat turn, honoring an optional
/// per-turn `chat_model` override (`lane:<id>`, `lane:<id>:<thinking>`, or
/// `thinking:<level>`). A pinned API account takes only the level, and an API default takes
/// neither. Never unlocks disabled, unconfigured, or unselected API routes.
pub(crate) fn native_lanes_for_chat(
    cfg: &EvaConfig,
    db: &EvaDb,
    chat_model: Option<&str>,
) -> Result<Vec<eva_router::Lane>, String> {
    if let Some(sign_in) = db.chat_sign_in() {
        return Ok(vec![sign_in.lane(chat_model.unwrap_or_default())?]);
    }
    let base = native_lanes(cfg, db);
    if db.chat_bridge().is_some() && !chat_model.is_some_and(|m| m.trim().starts_with("thinking:")) {
        return Ok(base);
    }
    if db.chat_bridge().is_none()
        && !db.chat_agent_default()
        && checked_provider_default(db, "eva").ok().flatten().is_some()
    {
        return Ok(base);
    }
    let Some(raw) = chat_model
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
    else {
        return Ok(base);
    };

    if raw.starts_with("lane:") {
        return named_native_lane(cfg, db, raw).map(|lane| vec![lane]);
    }

    at_level(base, Some(raw))
}

/// The same models at the level of a choice such as `thinking:high`. Another choice changes nothing.
pub(crate) fn at_level(mut lanes: Vec<eva_router::Lane>, chat_model: Option<&str>) -> Result<Vec<eva_router::Lane>, String> {
    if let Some(level) = chat_model.and_then(|m| m.trim().strip_prefix("thinking:")) {
        let norm = normalize_native_thinking(level)
            .ok_or("Invalid thinking level. Choose default, low, medium, high, xhigh, or max.")?;
        for lane in &mut lanes {
            crate::server_effort::choose(lane, norm);
        }
    }
    Ok(lanes)
}

pub(crate) fn bridge_lane(bridge:&crate::model_connections::Bridge) -> eva_router::Lane {
    eva_router::Lane {
            id: bridge.id().to_owned(),
            label: bridge.model().to_owned(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url: bridge.base.clone(),
                model: bridge.model().to_owned(),
                // The relay adds the real key. This only says that there is one.
                api_key: if bridge.keyless() { String::new() } else { "held-by-eva".into() },
                service: bridge.service(),
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                thinking_level: bridge.saved_effort(),
                ..connection_limits()
            },
            read_only: false,
        }
}

/// Limits of a saved connection. How long an answer can be comes from what the server or service
/// says about its model, so there is no fixed limit here.
pub(crate) fn connection_limits() -> eva_router::LaneLimits {
    eva_router::LaneLimits {
        thinking_headroom_tokens: eva_router::DEFAULT_THINKING_HEADROOM_TOKENS,
        ..Default::default()
    }
}

/// Resolve an explicit model independently of the primary Chat account or any
/// workstation default. Refuse ambiguous IDs and mirrored account records.
pub(crate) fn named_native_lane(cfg:&EvaConfig,db:&EvaDb,raw:&str)->Result<eva_router::Lane,String>{
    const MISSING:&str="The selected model lane is unavailable. Choose another model in Chat.";
    let rest=raw.strip_prefix("lane:").ok_or(MISSING)?;
    let base = rest.split(['/', ':']).next().unwrap_or(rest);
    if eva_turns::plan::id(base).is_some() || eva_plugins::profiles::valid_id(base) {
        return lent::named(cfg, db, rest).map_err(|_| MISSING.into());
    }
    let identifies = |id: &str| id == rest || rest.rsplit_once(':').is_some_and(|(base, _)| id == base);
    let mut candidates = cfg.effective_lanes();
    let configured = candidates.iter().any(|l| identifies(&l.id)) || cfg.lanes.iter().any(|l| identifies(&l.id));
    if !configured {
        candidates.extend(crate::vertex_accounts::choices(cfg, db));
    }
    let saved=db.open_conn().ok().and_then(|conn|all(&conn).ok()).ok_or(MISSING)?;
    let not_ready = cfg.lane_not_ready_reasons();
    candidates.retain(|l| crate::work_sessions::native_tool_lane(l)
        && !not_ready.contains_key(&l.id) && !saved.iter().any(|p| p.id == l.id));
    let mut matches=candidates.into_iter().filter_map(|mut lane|{
        if lane.id!=rest {
            let (id,effort)=rest.rsplit_once(':')?;
            if id!=lane.id{return None;}
            let effort=normalize_native_thinking(effort)?;
            crate::server_effort::choose(&mut lane, effort);
        }
        Some(lane)
    });
    let Some(lane)=matches.next() else{
        if configured || saved.iter().any(|p| identifies(&p.id)) {
            return Err(crate::harness_chat::next_step::key_missing(cfg, Some(rest)).unwrap_or_else(|| MISSING.into()));
        }
        return lent::named(cfg, db, rest).map_err(|_| MISSING.into());
    };
    if matches.next().is_some(){return Err(MISSING.into())}
    Ok(lane)
}

#[cfg(test)]
mod native_chat_override_tests {
    use super::*;

    #[test]
    fn native_lanes_for_chat_selects_lane_and_thinking_and_respects_guards() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(
            r#"
[[lanes]]
id = "vertex-main"
label = "Vertex Main"
kind = "vertex"
enabled = true
project_id = "example-project"
location = "global"
model = "gemini-4-neon"

[[lanes]]
id = "local-llm"
label = "Local LLM"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:8080/v1"
model = "local-demo-7b"

[[lanes]]
id = "disabled-lane"
label = "Disabled"
kind = "openai"
enabled = false
base_url = "http://127.0.0.1:8081/v1"
model = "disabled-demo"
"#,
        )
        .unwrap();

        // Explicit lane + xhigh thinking selects only that lane with thinking applied.
        let pinned = native_lanes_for_chat(&cfg, &db, Some("lane:vertex-main:xhigh")).unwrap();
        assert_eq!(pinned.len(), 1);
        assert_eq!(pinned[0].id, "vertex-main");
        assert_eq!(pinned[0].limits.thinking_level, "xhigh");

        // Explicit lane + max thinking also works.
        let maxed = native_lanes_for_chat(&cfg, &db, Some("lane:vertex-main:max")).unwrap();
        assert_eq!(maxed.len(), 1);
        assert_eq!(maxed[0].limits.thinking_level, "max");

        // thinking:<level> updates the ready lanes that take one and keeps the fallback order.
        let thought = native_lanes_for_chat(&cfg, &db, Some("thinking:high")).unwrap();
        let enabled_thought: Vec<_> = thought.iter().filter(|l| l.enabled).collect();
        assert_eq!(enabled_thought.len(), 2);
        assert_eq!(enabled_thought[0].id, "vertex-main");
        assert_eq!(enabled_thought[0].limits.thinking_level, "high");
        assert_eq!(enabled_thought[1].id, "local-llm");
        // A local server says at the start of the turn whether it takes this level.
        assert_eq!(enabled_thought[1].limits.thinking_level, "high");

        // The model's own level is a choice too, and not the same as no choice.
        let own = native_lanes_for_chat(&cfg, &db, Some("lane:local-llm:default")).unwrap();
        assert_eq!(own[0].limits.thinking_level, "default");
        assert_eq!(native_lanes_for_chat(&cfg, &db, Some("lane:local-llm")).unwrap()[0].limits.thinking_level, "");
        assert_eq!(native_lanes_for_chat(&cfg, &db, Some("lane:vertex-main:default")).unwrap()[0].limits.thinking_level, "");

        // Disabled or missing lanes and invalid thinking levels are rejected cleanly.
        assert!(native_lanes_for_chat(&cfg, &db, Some("lane:disabled-lane")).is_err());
        assert!(native_lanes_for_chat(&cfg, &db, Some("lane:missing")).is_err());
        assert!(native_lanes_for_chat(&cfg, &db, Some("lane:vertex-main:bogus")).is_err());
        assert!(native_lanes_for_chat(&cfg, &db, Some("thinking:bogus")).is_err());

        // Non-lane/non-thinking selector (e.g. from another engine) safely falls back to base lanes.
        let passthrough = native_lanes_for_chat(&cfg, &db, Some("openai-codex/gpt-5.3-codex")).unwrap();
        assert_eq!(passthrough.iter().filter(|l| l.enabled).count(), 2);

        // When a shared provider default is pinned, chat_model does not bypass it.
        let rec = new_openrouter_sign_in("Router".into(), "openrouter/auto".into(), "low".into());
        save_shared_provider(&db, "owner", &rec, "fake-key-value", true, true).unwrap();
        let guarded = native_lanes_for_chat(&cfg, &db, Some("lane:vertex-main:max")).unwrap();
        assert_eq!(guarded.len(), 1);
        assert_eq!(guarded[0].id, rec.id);
    }

    #[test]
    fn saved_connections_and_configured_lanes_default_to_600s_silence_and_keep_overrides() {
        assert_eq!(connection_limits().timeout_secs, 600);

        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let cfg: EvaConfig = toml::from_str(
            r#"
[[lanes]]
id = "vertex-default"
label = "Vertex Default"
kind = "vertex"
enabled = true
project_id = "demo-project"
location = "global"
model = "gemini-4-neon"

[[lanes]]
id = "openai-default"
label = "OpenAI Default"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:8080/v1"
model = "demo-model"

[[lanes]]
id = "openai-short"
label = "OpenAI Short"
kind = "openai"
enabled = true
base_url = "http://127.0.0.1:8081/v1"
model = "demo-model"
timeout_secs = 45

[[lanes]]
id = "vertex-long"
label = "Vertex Long"
kind = "vertex"
enabled = true
project_id = "demo-project"
location = "global"
model = "gemini-4-neon"
timeout_secs = 900
"#,
        )
        .unwrap();

        let lanes = native_lanes_for_chat(&cfg, &db, None).unwrap();
        let timeout_of = |id: &str| {
            lanes
                .iter()
                .find(|l| l.id == id)
                .unwrap_or_else(|| panic!("missing lane {id}"))
                .limits
                .timeout_secs
        };
        assert_eq!(timeout_of("vertex-default"), 600);
        assert_eq!(timeout_of("openai-default"), 600);
        assert_eq!(timeout_of("openai-short"), 45);
        assert_eq!(timeout_of("vertex-long"), 900);

        let rec = new_openrouter_sign_in("Router".into(), "openrouter/auto".into(), String::new());
        save_shared_provider(&db, "owner", &rec, "demo-key-value", true, true).unwrap();
        let saved_lane = shared_provider_to_lane(&db, &rec).unwrap();
        assert_eq!(saved_lane.limits.timeout_secs, 600);
        let routed = native_lanes(&cfg, &db);
        assert_eq!(routed.len(), 1);
        assert_eq!(routed[0].limits.timeout_secs, 600);
    }
}
