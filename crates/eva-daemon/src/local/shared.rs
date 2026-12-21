//! A saved API connection has one identity, even when two accounts use the
//! same model. Lookup and selection use that identity, never a model name.
use super::*;
use eva_local::LocalError;
use eva_plugins::Vault;

pub(super) const SHARED_HARNESSES: &[&str] = &["eva", "omp", "freehand", "pi"];

// Managed OpenRouter connections stay in their original system vault slots.
// Tests use only the vault inside the temporary database's directory.
pub(super) fn provider_vault(db: &EvaDb, managed: bool) -> Box<dyn Vault> {
    #[cfg(test)]
    {
        let _ = managed;
        Box::new(eva_plugins::FileVault::in_dir(db.data_dir()))
    }
    #[cfg(not(test))]
    if managed {
        Box::new(eva_plugins::SystemVault::new())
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

    pub(crate) fn local_server(&self) -> bool {
        self.eva_local() || (self.provider == "openai_compat" && valid_endpoint(&self.base_url, true))
    }

    pub(crate) fn resolve_key(&self, db: &EvaDb) -> Option<String> {
        if self.eva_local() {
            eva_engines::serve::managed_model_key(
                &eva_engines::RealHost::new(), &db.data_dir(), &self.base_url, &self.model,
            )
        } else if self.keyless {
            Some(String::new())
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

    pub(crate) fn stored_slot_valid(&self) -> bool {
        if self.eva_local() {
            !self.keyless && self.vault_slot.is_empty() && self.account_id.is_none()
        } else if self.keyless {
            self.vault_slot.is_empty()
        } else {
            self.vault_slot == format!("lane:{}", self.account_id.as_ref().unwrap_or(&self.id))
        }
    }

    pub(crate) fn api_base(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if let Some(base) = base.strip_suffix("/chat/completions") {
            base.into()
        } else if base.ends_with("/v1") {
            base.into()
        } else {
            format!("{base}/v1")
        }
    }

    pub(crate) fn supported(&self) -> bool {
        self.enabled
            && valid_model(&self.model)
            && matches!(
                self.reasoning_effort.as_str(),
                "" | "auto" | "low" | "medium" | "high" | "xhigh" | "max"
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
        if matches!(effort, "" | "auto") {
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

mod models;
pub(crate) use models::is_free_model;
pub(super) use models::{add_model, all, remove_model, update_provider, MODELS_ATTACHED};
pub(super) use models::{prepare_model, append_models, AddError, ModelInput};
mod storage;
pub(crate) use storage::{clear_shared_default, unique_connection_name, new_openrouter_sign_in, save_reviewed_provider, DefaultsRevision};
pub(super) use storage::{begin_edit, check_preferred, conflict, prefer_lane, read_setting, remove_default, set_provider_default, write_setting};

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
    if rec.is_some_and(|p| !p.supported()) {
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
    if !db.chat_agent_default() {
        match checked_provider_default(db, "eva") {
            Ok(Some(rec)) => return shared_provider_to_lane(db, &rec).into_iter().collect(),
            Ok(None) => {}
            Err(_) => return Vec::new(),
        }
    }
    native_agent_lanes(cfg, db)
}

/// An explicit Native agent default has the same meaning after a handoff
/// to Work. It excludes shared API accounts, even if an old file mirrors one.
pub(crate) fn native_agent_lanes(cfg: &EvaConfig, db: &EvaDb) -> Vec<eva_router::Lane> {
    let mut lanes = cfg.ready_lanes();
    let Some(saved) = db.open_conn().ok().and_then(|conn| all(&conn).ok()) else {
        return Vec::new();
    };
    lanes.retain(|lane| !saved.iter().any(|p| p.id == lane.id));
    // Guarded follow-ups choose Agent default too. A native lane selected in
    // Models is part of that default. An API account needs its own route.
    let Ok(defaults) = read_harness_defaults_map(db) else {
        return Vec::new();
    };
    let entry = defaults.get("local").and_then(|local| local.get("eva"));
    if let Some(id) = entry
        .filter(|e| e.default_account_id.is_empty())
        .and_then(|e| e.default_preset.strip_prefix("lane:"))
    {
        lanes.extend(crate::vertex_accounts::choices(cfg, db));
        lanes.retain(|l| l.enabled && l.id == id && !matches!(l.kind, eva_router::LaneKind::Cli { .. }));
    }
    lanes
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
/// `thinking:<level>`) strictly when no pinned API account bridge or API default
/// is active. Never unlocks disabled, unconfigured, or unselected API routes.
pub(crate) fn native_lanes_for_chat(
    cfg: &EvaConfig,
    db: &EvaDb,
    chat_model: Option<&str>,
) -> Result<Vec<eva_router::Lane>, String> {
    let base = native_lanes(cfg, db);
    if db.chat_bridge().is_some() {
        return Ok(base);
    }
    if !db.chat_agent_default() && checked_provider_default(db, "eva").ok().flatten().is_some() {
        return Ok(base);
    }
    let Some(raw) = chat_model
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("default"))
    else {
        return Ok(base);
    };

    if let Some(level) = raw.strip_prefix("thinking:") {
        let Some(norm) = normalize_native_thinking(level) else {
            return Err(
                "Invalid thinking level. Choose default, low, medium, high, xhigh, or max.".into(),
            );
        };
        let mut lanes = base;
        for lane in &mut lanes {
            if !matches!(lane.kind, eva_router::LaneKind::Cli { .. }) {
                lane.limits.thinking_level = norm.to_string();
            }
        }
        return Ok(lanes);
    }

    if raw.starts_with("lane:") {
        return named_native_lane(cfg, db, raw).map(|lane| vec![lane]);
    }

    Ok(base)
}

pub(crate) fn bridge_lane(bridge:&crate::model_connections::Bridge) -> eva_router::Lane {
    eva_router::Lane {
            id: bridge.id().to_owned(),
            label: bridge.model().to_owned(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url: bridge.base.clone(),
                model: bridge.model().to_owned(),
                api_key: String::new(),
            },
            purposes: Vec::new(),
            limits: eva_router::LaneLimits {
                timeout_secs: 180,
                max_output_tokens: Some(8192),
                ..Default::default()
            },
            read_only: false,
        }
}

/// Resolve an explicit model independently of the primary Chat account or any
/// workstation default. Refuse ambiguous IDs and mirrored account records.
pub(crate) fn named_native_lane(cfg:&EvaConfig,db:&EvaDb,raw:&str)->Result<eva_router::Lane,String>{
    const MISSING:&str="The selected model lane is unavailable. Choose another model in Chat.";
    let rest=raw.strip_prefix("lane:").ok_or(MISSING)?;
    let mut candidates=cfg.ready_lanes();
    candidates.extend(crate::vertex_accounts::choices(cfg, db));
    let saved=db.open_conn().ok().and_then(|conn|all(&conn).ok()).ok_or(MISSING)?;
    candidates.retain(|l|l.enabled && !matches!(l.kind,eva_router::LaneKind::Cli{..}) && !saved.iter().any(|p|p.id==l.id));
    let mut matches=candidates.into_iter().filter_map(|mut lane|{
        if lane.id!=rest {
            let (id,effort)=rest.rsplit_once(':')?;
            if id!=lane.id{return None;}
            lane.limits.thinking_level=normalize_native_thinking(effort)?.to_string();
        }
        Some(lane)
    });
    let lane=matches.next().ok_or(MISSING)?;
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

        // thinking:<level> updates all ready non-CLI lanes while keeping fallback order.
        let thought = native_lanes_for_chat(&cfg, &db, Some("thinking:high")).unwrap();
        let enabled_thought: Vec<_> = thought.iter().filter(|l| l.enabled).collect();
        assert_eq!(enabled_thought.len(), 2);
        assert_eq!(enabled_thought[0].id, "vertex-main");
        assert_eq!(enabled_thought[0].limits.thinking_level, "high");
        assert_eq!(enabled_thought[1].id, "local-llm");
        assert_eq!(enabled_thought[1].limits.thinking_level, "high");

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
}
