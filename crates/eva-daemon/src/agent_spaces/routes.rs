//! Exact Native routes for agent choices and owner-selected presets.
use super::{AppState, EvaDb, Model, Options};
use crate::{agent_profiles::lent, config::EvaConfig, local, model_connections::Bridge};
use eva_router::{Lane, ModelPurpose};
use std::borrow::Cow;
use std::collections::BTreeSet;

/// New clients submit the lineup the person saw. Missing is an older
/// caller. Explicit null means the picker showed no active preset.
pub(crate) fn reviewed_preset(
    headers: &axum::http::HeaderMap,
) -> Result<Option<Option<eva_helpers::presets::Preset>>, &'static str> {
    headers.get("x-eva-native-preset").map(|raw| {
        serde_json::from_slice(raw.as_bytes()).map_err(|_| "Review the Native preset before sending.")
    }).transpose()
}

const REFRESH: &str =
    "The agent's model settings changed. Refresh Chat and check the selected models.";
const UNAVAILABLE: &str =
    "A selected backup or worker model is unavailable. Check this agent’s models in Agents.";

impl Model {
    /// Whether Eva Native asks the ChatGPT sign-in in `profile`, which can have a model of its own.
    pub(super) fn uses_sign_in(&self) -> bool {
        self.engine == "harness" && lent::names_sign_in(&self.profile)
    }

    /// The name of the lane that answers.
    fn native_id(&self) -> Option<Cow<'_, str>> {
        if self.engine != "harness" {
            return None;
        }
        if self.uses_sign_in() {
            lent::target(&self.profile, &self.selector()).ok().map(|(lane, _)| lane.into())
        } else if self.profile.is_empty() {
            self.model
                .strip_prefix("lane:")
                .filter(|id| !id.is_empty() && !id.contains(':'))
                .map(Cow::from)
        } else if self.model.is_empty()
            && (self.profile.starts_with("shared:")
                || crate::model_connections::managed_id(&self.profile))
        {
            Some(self.profile.as_str().into())
        } else {
            None
        }
    }

    pub(crate) fn selector(&self) -> String {
        crate::agent_profiles::choice::join(&self.model, &self.effort)
    }
}

impl Options {
    pub(super) fn requires_local(&self, model: &Model) -> bool {
        self.local_model_only
            && self.model.engine == model.engine
            && self.model.profile == model.profile
            && self.model.model == model.model
    }
}

// A relay runs on loopback even when the account behind it is hosted. Use
// its pinned service address. Without a relay, inspect the actual resolved lane.
const MOVED: &str = "This agent’s model is no longer local. Check its address or choose another model.";

pub(crate) fn check_local_model(
    prefs: Option<&super::Preferences>,
    selector: Option<&str>,
    bridge: Option<&Bridge>,
    lanes: &[Lane],
) -> Result<(), String> {
    let Some(p) = prefs.filter(|p| p.options.local_model_only) else { return Ok(()) };
    let saved = &p.options.model;
    if let Some(bridge) = bridge {
        // The person can explicitly choose a different account in Chat.
        if bridge.id() != saved.profile {
            return Ok(());
        }
        if !crate::model_catalog::address_place(&bridge.service()).is_local() {
            return Err(MOVED.into());
        }
    } else if let Some(chosen) = selector.and_then(|s| s.strip_prefix("lane:")) {
        // Both the explicit choice and the resolved ID must differ. A change
        // of effort or a routine's short name for an account still counts.
        let id = saved.model.strip_prefix("lane:").or_else(|| saved.profile.strip_prefix("shared:"));
        let selected = chosen.split(':').next();
        if selected != id && matches!(lanes, [lane] if Some(lane.id.as_str()) != id && lane.id != saved.profile) {
            return Ok(());
        }
    }
    if lanes.len() != 1 || crate::model_catalog::classify_lane(&lanes[0]).0 != crate::model_catalog::CATEGORY_LOCAL {
        return Err(MOVED.into());
    }
    Ok(())
}

impl super::Preferences {
    pub(crate) fn has_own_model(&self) -> bool {
        self.options.model != Model::default()
    }

    pub(crate) fn context_window(&self) -> Option<(String, usize)> {
        let n = self.options.context_window;
        (!self.archived && n > 0)
            .then(|| self.options.model.native_id().map(|id| (id.into_owned(), n)))
            .flatten()
    }
}

/// The model that `m` names outright, for a turn without a chat around it. An API account is none:
/// it answers through a relay that only a chat opens.
fn direct(cfg: &EvaConfig, db: &EvaDb, m: &Model) -> Option<Result<Lane, &'static str>> {
    if m.native_id().is_none() || !(m.profile.is_empty() || m.uses_sign_in()) {
        return None;
    }
    let lane = if m.uses_sign_in() {
        lent::chosen(cfg, db, &m.profile, &m.selector()).ok()
    } else {
        local::named_native_lane(cfg, db, &m.selector()).ok()
    };
    Some(lane.ok_or(GONE))
}
const GONE: &str = "The model of this agent is not available. Choose another one in Agents.";

/// The saved API account that `m` names, as Eva uses the default one.
fn account(db: &EvaDb, m: &Model) -> Option<Lane> {
    let saved = local::shareable_providers(db).into_iter().find(|p| p.connection_id() == m.profile)?;
    let mut lane = local::shared_provider_to_lane(db, &saved).filter(|lane| lane.enabled)?;
    if !m.effort.is_empty() {
        crate::server_effort::choose(&mut lane, &m.effort);
    }
    Some(lane)
}

/// The models that may answer for an agent with a model of its own in Eva Native: that one and the
/// backups chosen with it, never another one. `None` when Eva's order answers for this agent.
pub(crate) fn own(cfg: &EvaConfig, db: &EvaDb, prefs: Option<&super::Preferences>) -> Option<Result<Vec<Lane>, String>> {
    let options = &prefs?.options;
    let find = |m: &Model| {
        m.native_id()?;
        Some(direct(cfg, db, m).unwrap_or_else(|| account(db, m).ok_or(GONE)))
    };
    let main = match find(&options.model)? {
        Ok(lane) => lane,
        Err(gone) => return Some(Err(gone.into())),
    };
    let read_only = main.read_only;
    let backups = options.fallbacks.iter().filter_map(|m| {
        let mut lane = find(m)?.ok()?;
        lane.read_only |= read_only;
        Some(lane)
    });
    let lanes = std::iter::once(main).chain(backups).collect::<Vec<_>>();
    Some(check_local_model(prefs, None, None, &lanes).map(|_| lanes))
}

/// The models that answer without a chat around it, such as in a routine: the agent's own, or
/// Eva's order.
pub(crate) fn without_chat(cfg: &EvaConfig, db: &EvaDb, prefs: Option<&super::Preferences>) -> Result<Vec<Lane>, String> {
    own(cfg, db, prefs).unwrap_or_else(|| Ok(local::native_lanes(cfg, db)))
}

/// A preview must show the same Native lineup that the scheduler will use.
pub(crate) fn routine_routes(
    cfg: &EvaConfig,
    db: &EvaDb,
    dot: &crate::db::DotProfile,
    prefs: Option<&super::Preferences>,
    model: &str,
    allow_agents: bool,
    workers_requested: bool,
) -> Result<(Vec<Lane>, ModelPurpose, bool, Helper), String> {
    let mut lanes = match model {
        "" => without_chat(cfg, db, prefs)?,
        chosen => crate::work_sessions::chosen_lanes(cfg, db, chosen)?,
    };
    check_local_model(prefs, Some(model), None, &lanes)?;
    let pinned = !model.is_empty()
        || prefs.is_some_and(|p| p.has_own_model())
        || !matches!(local::checked_provider_default(db, "eva"), Ok(None));
    let preset = if pinned { None } else { apply_agent_preset(cfg, db, &mut lanes, &dot.id)? };
    lent::check_accounts(db, &mut lanes)?;
    let purpose = if preset.is_some() { ModelPurpose::Reasoning } else { crate::router::purpose_for_dot(&dot.id) };
    let cap = super::CapabilityLevel::from_str_lossy(&dot.capability);
    let eligible = allow_agents && matches!(cap, super::CapabilityLevel::Orchestrator | super::CapabilityLevel::WorktreeWrite);
    // A pinned routine cannot send a task elsewhere. An unavailable worker
    // must not silently turn an automatic handoff into a second main call.
    let offer = prefs.is_some_and(|p| p.options.offer_worker && !p.options.local_model_only);
    let agent_worker = if eligible && model.is_empty() && (workers_requested || offer) {
        work_helper(cfg, db, prefs)
    } else {
        None
    };
    let team_enabled = eligible && (preset.is_some() || workers_requested || agent_worker.is_some());
    let helper = Helper::for_turn(cfg, db, agent_worker, preset.as_ref().filter(|_| team_enabled))?;
    Ok((lanes, purpose, team_enabled, helper))
}

/// Only for an automatic selection. Keep the primary and its worker
/// together for this turn even if the owner changes the default.
pub(crate) fn apply_preset(
    cfg: &EvaConfig,
    db: &EvaDb,
    lanes: &mut Vec<Lane>,
) -> Result<Option<eva_helpers::presets::Preset>, String> {
    apply_agent_preset(cfg, db, lanes, "")
}

pub(crate) fn apply_agent_preset(
    cfg: &EvaConfig,
    db: &EvaDb,
    lanes: &mut Vec<Lane>,
    agent: &str,
) -> Result<Option<eva_helpers::presets::Preset>, String> {
    // A named sign-in (including a saved Google model) takes precedence
    // over the computer-wide preset just as a named API account does.
    if local::native_lane_default(db).is_some() {
        return Ok(None);
    }
    let Some(preset) = eva_helpers::presets::for_agent(&db.data_dir(), agent)? else {
        return Ok(None);
    };
    *lanes = vec![preset_lane(cfg, db, &preset.primary)?];
    Ok(Some(preset))
}

pub(crate) fn preset_lane(cfg: &EvaConfig, db: &EvaDb, id: &str) -> Result<Lane, String> {
    let mut matching = local::preset_lanes(cfg, db).into_iter().filter(|l| l.id == id);
    match (matching.next(), matching.next()) {
        (Some(lane), None) => Ok(lane),
        _ => Err(format!("Native preset model {id} is unavailable. Check Models or run eva native list.")),
    }
}

/// A worker belongs to the reviewed agent or to a specific primary.
/// Without either choice, it follows the actual model that took the turn.
pub(crate) struct Helper {
    pub(crate) routes: eva_helpers::presets::Routes,
    dedicated: Option<Lane>,
    primary: Option<String>,
}

impl Helper {
    pub(crate) fn for_turn(
        cfg: &EvaConfig,
        db: &EvaDb,
        agent: Option<Lane>,
        preset: Option<&eva_helpers::presets::Preset>,
    ) -> Result<Self, String> {
        if agent.is_none() {
            if let Some(p) = preset {
                let dedicated = p.worker_for(&p.primary)
                    .map(|id| preset_lane(cfg, db, id)).transpose()?;
                return Ok(Self { routes: p.resolve(|id| preset_lane(cfg, db, id))?, dedicated, primary: Some(p.primary.clone()) });
            }
        }
        Ok(Self { routes: Default::default(), dedicated: agent, primary: None })
    }

    pub(crate) fn for_lane(&self, active: Option<&Lane>) -> Option<Lane> {
        let active = active?;
        let matched = self.primary.as_ref().is_none_or(|id| id == &active.id);
        Some(self.dedicated.as_ref().filter(|_| matched).unwrap_or(active).clone())
    }
}

/// The models that may read the chats of this agent, such as to shorten them.
pub(crate) fn of(cfg: &EvaConfig, db: &EvaDb, id: &str) -> Result<Vec<Lane>, String> {
    own(cfg, db, super::load(db, id)?.as_ref()).unwrap_or_else(|| Ok(cfg.answering_lanes()))
}

/// The worker model of this agent for a Work session. Without one, or when it cannot answer without
/// a chat around it, helpers use the model of the session.
pub(crate) fn work_helper(cfg: &EvaConfig, db: &EvaDb, prefs: Option<&super::Preferences>) -> Option<Lane> {
    let own = prefs.filter(|p| !p.archived).map(|p| &p.options.worker_model).filter(|m| **m != Model::default())?;
    let mut lane = vec![direct(cfg, db, own)?.ok().filter(|lane| lane.enabled)?];
    lent::check_accounts(db, &mut lane).ok()?;
    lane.pop()
}

pub(super) fn validate(db: &EvaDb, opt: &Options) -> Result<(), String> {
    if opt.context_window > 0
        && (!(2048..=1_048_576).contains(&opt.context_window) || opt.model.native_id().is_none())
    {
        return Err("Choose a specific Eva Native model and a context of 2,048 to 1,048,576 tokens, or leave it on Auto.".into());
    }
    super::validate_model(db, &opt.model)?;
    if opt.fallbacks.len() > 3 {
        return Err("Use up to three backup models.".into());
    }
    if opt.offer_worker && (opt.local_model_only || opt.worker_model == Model::default()) {
        return Err("Choose a worker model before enabling automatic handoffs.".into());
    }
    if opt.fallbacks.is_empty() && opt.worker_model == Model::default() {
        return Ok(());
    }
    let mut ids = BTreeSet::new();
    for m in std::iter::once(&opt.model).chain(&opt.fallbacks) {
        super::validate_model(db, m)?;
        let id = m
            .native_id()
            .ok_or("Choose a specific Eva Native model for the main route and each backup.")?;
        if !ids.insert(id) {
            return Err("Choose a different model or account for each backup.".into());
        }
    }
    if opt.worker_model != Model::default() {
        super::validate_model(db, &opt.worker_model)?;
        opt.worker_model
            .native_id()
            .ok_or("Choose an Eva Native model for workers.")?;
    }
    Ok(())
}

pub(crate) struct Plan {
    primary: String,
    revision: i64,
    backups: Vec<Lane>,
    worker: Option<Lane>,
    // Scoped to the running turn. Dropping the last handle stops the relays.
    relays: Vec<Bridge>,
}
impl Plan {
    async fn resolve(&mut self, st: &AppState, m: &Model) -> Result<Lane, &'static str> {
        let id = m.native_id().ok_or(REFRESH)?;
        let lane = if m.profile.is_empty() {
            local::named_native_lane(&st.cfg, &st.db, &m.selector()).map_err(|_| UNAVAILABLE)?
        } else if m.uses_sign_in() {
            lent::chosen(&st.cfg, &st.db, &m.profile, &m.selector()).map_err(|_| UNAVAILABLE)?
        } else {
            // The level of an account's model comes with the message, so a stand-in has none.
            if !m.effort.is_empty() {
                return Err(UNAVAILABLE);
            }
            if let Some(b) = self.relays.iter().find(|b| b.id() == id.as_ref()) {
                return Ok(local::bridge_lane(b));
            }
            let manager = st.work_sessions.as_ref().ok_or(UNAVAILABLE)?;
            let bridge = Bridge::native_alternate(manager.accounts.clone(), &id)
                .await
                .map_err(|_| UNAVAILABLE)?;
            let lane = local::bridge_lane(&bridge);
            self.relays.push(bridge);
            lane
        };
        if lane.id != id.as_ref() || !lane.enabled {
            return Err(UNAVAILABLE);
        }
        Ok(lane)
    }

    pub(crate) fn bind(
        &self,
        db: &EvaDb,
        lanes: &mut Vec<Lane>,
        purpose: ModelPurpose,
        sandbox: bool,
    ) -> Result<Option<Lane>, String> {
        if sandbox
            || !db.direct_chat
            || !db
                .agent
                .as_ref()
                .is_some_and(|p| !p.archived && p.revision == self.revision)
            || lanes.len() != 1
            || lanes[0].id != self.primary
            || !lanes[0].enabled
            || !lanes[0].matches_purpose(purpose)
        {
            return Err(REFRESH.into());
        }
        if self
            .backups
            .iter()
            .chain(self.worker.iter())
            .any(|l| !l.enabled || !l.matches_purpose(purpose))
        {
            return Err(UNAVAILABLE.into());
        }
        let read_only = lanes[0].read_only;
        lanes.extend(self.backups.iter().cloned().map(|mut l| {
            l.read_only |= read_only;
            l
        }));
        Ok(self.worker.clone())
    }
}

fn reviewed(
    db: &EvaDb,
    id: &str,
    profile: Option<&str>,
    selector: Option<&str>,
) -> Result<super::Preferences, &'static str> {
    if !db.direct_chat {
        return Err(REFRESH);
    }
    let p = super::load(db, id).ok().flatten().ok_or(REFRESH)?;
    let m = &p.options.model;
    if p.archived
        || db.reviewed_agent_revision != Some(p.revision)
        || m.native_id().is_none()
        || m.profile != profile.unwrap_or_default()
        || m.selector() != selector.unwrap_or_default()
        || validate(db, &p.options).is_err()
    {
        return Err(REFRESH);
    }
    Ok(p)
}

pub(crate) async fn prepare(
    st: &AppState,
    db: &EvaDb,
    id: &str,
    profile: Option<&str>,
    selector: Option<&str>,
) -> Result<Plan, &'static str> {
    let p = reviewed(db, id, profile, selector)?;
    let mut plan = Plan {
        primary: p.options.model.native_id().ok_or(REFRESH)?.into_owned(),
        revision: p.revision,
        backups: Vec::new(),
        worker: None,
        relays: Vec::new(),
    };
    for choice in &p.options.fallbacks {
        let lane = plan.resolve(st, choice).await?;
        plan.backups.push(lane);
    }
    if super::may_ask_others(Some(&p)) && p.options.worker_model != Model::default() {
        plan.worker = Some(plan.resolve(st, &p.options.worker_model).await?);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::super::{apply, Edit};
    use super::*;
    use serde_json::json;
    fn lane(id: &str) -> Lane {
        Lane {
            id: id.into(),
            label: id.into(),
            enabled: true,
            kind: eva_router::LaneKind::OpenAi {
                base_url: "https://example.com/v1".into(),
                model: id.into(),
                api_key: String::new(),
                service: String::new(),
            },
            purposes: Vec::new(),
            limits: Default::default(),
            read_only: false,
        }
    }
    fn model(id: &str) -> Model {
        Model {
            engine: "harness".into(),
            model: format!("lane:{id}"),
            ..Default::default()
        }
    }
    fn item() -> Edit {
        serde_json::from_value(json!({"name":"Research", "id":"", "revision":0, "read_only":true,
            "options":{"model":{"engine":"harness","model":"lane:primary","effort":"high"},
                "fallbacks":[{"engine":"harness","profile":"shared:reference"},{"engine":"harness","model":"lane:secondary"}],
                "worker_model":{"engine":"harness","model":"lane:quick"}}})).unwrap()
    }
    #[test]
    fn a_routine_backup_cannot_raise_the_primary_models_access() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let mut cfg = EvaConfig::default();
        for id in ["primary", "secondary"] {
            cfg.lanes.push(crate::tests::make_openai_lane(
                id, id, "http://127.0.0.1:9000/v1", id, id == "primary",
            ));
        }
        let mut edit = item();
        edit.options.fallbacks = vec![model("secondary")];
        edit.options.worker_model = Model::default();
        let id = apply(&db, edit).unwrap();
        let prefs = super::super::load(&db, &id).unwrap().unwrap();
        let lanes = without_chat(&cfg, &db, Some(&prefs)).unwrap();
        assert_eq!(lanes.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["primary", "secondary"]);
        assert!(lanes.iter().all(|l| l.read_only));
    }

    #[test]
    fn old_agents_have_no_alternates_and_only_explicit_native_pins_can_add_them() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let old: Options = serde_json::from_str("{}").unwrap();
        assert!(old.fallbacks.is_empty() && old.worker_model == Model::default());
        let opts = item().options;
        validate(&db, &opts).unwrap();
        let bad = |m: Model| {
            assert!(validate(
                &db,
                &Options {
                    model: m,
                    ..opts.clone()
                }
            )
            .is_err())
        };
        bad(Model::default());
        bad(Model {
            engine: "harness".into(),
            ..Default::default()
        });
        bad(Model {
            engine: "omp".into(),
            model: "review".into(),
            ..Default::default()
        });
        bad(model("secondary"));
        bad(model("ambiguous:low"));
        bad(Model {
            profile: "shared:reference".into(),
            engine: "harness".into(),
            ..Default::default()
        });
        let mut too_many = opts.clone();
        too_many.fallbacks.extend([model("third"), model("fourth")]);
        assert!(validate(&db, &too_many).is_err());
        let mut borrowed = opts;
        borrowed.worker_model = Model {
            engine: "harness".into(),
            profile: "shared:outside".into(),
            model: "lane:one".into(),
            ..Default::default()
        };
        assert!(validate(&db, &borrowed).is_err());
    }
    #[cfg(unix)]
    #[test]
    fn a_routine_is_answered_by_the_model_of_its_agent() {
        let dir = tempfile::tempdir().unwrap();
        let db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        lent::made_up::install(&db, "subject");
        let lane = |id: &str| format!("[[lanes]]\nid = \"{id}\"\nkind = \"openai\"\nbase_url = \"http://127.0.0.1:9/v1\"\nmodel = \"demo\"\n");
        let cfg: EvaConfig = toml::from_str(&(lane("first") + &lane("secondary"))).unwrap();
        let answers = |model: serde_json::Value| {
            let mut edit = item();
            edit.name = uuid::Uuid::new_v4().to_string();
            edit.options.worker_model = Model::default();
            edit.options.model = serde_json::from_value(model).unwrap();
            if edit.options.model == Model::default() {
                edit.options.fallbacks.clear();
            }
            let id = apply(&db, edit).unwrap();
            let lanes = without_chat(&cfg, &db, super::super::load(&db, &id).unwrap().as_ref());
            lanes.map(|lanes| lanes.into_iter().map(|l| (l.id, l.limits.thinking_level)).collect::<Vec<_>>())
        };
        let on = |id: &str, level: &str| (id.to_string(), level.to_string());
        let plan = json!({"engine":"harness","profile":"codex","model":"demo-small","effort":"low"});
        assert_eq!(answers(plan).unwrap(), [on("codex/demo-small", "low"), on("secondary", "")]);
        let own = json!({"engine":"harness","model":"lane:first"});
        assert_eq!(answers(own).unwrap(), [on("first", ""), on("secondary", "")]);
        assert_eq!(answers(json!({})).unwrap(), [on("first", ""), on("secondary", "")], "Eva's order");
        assert!(answers(json!({"engine":"harness","model":"lane:gone"})).unwrap_err().contains("in Agents"));
        // A saved API account answers itself. When it is gone, nothing takes its place.
        let account = json!({"engine":"harness","profile":"shared:one"});
        assert!(answers(account.clone()).unwrap_err().contains("in Agents"));
        let saved = local::SharedProviderRecord {
            account_id: None, id: "one".into(), label: "Demo".into(), provider: "openai_compat".into(), model: "demo".into(),
            base_url: "http://127.0.0.1:9/v1".into(), vault_slot: String::new(), reasoning_effort: String::new(),
            created_at: String::new(), keyless: true, enabled: true,
        };
        local::save_shared_provider(&db, "owner", &saved, "", false, false).unwrap();
        assert_eq!(answers(account).unwrap(), [on("one", ""), on("secondary", "")]);
    }
    #[test]
    fn alternate_routes_require_current_desktop_revision_and_exact_main_model_or_account() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let id = apply(&db, item()).unwrap();
        let primary = Some("lane:primary:high");
        assert!(reviewed(&db, &id, None, primary).is_err());
        db.direct_chat = true;
        assert!(reviewed(&db, &id, None, primary).is_err());
        db.reviewed_agent_revision = Some(1);
        assert!(reviewed(&db, &id, Some("shared:other"), primary).is_err());
        assert!(reviewed(&db, &id, None, Some("lane:primary:low")).is_err());
        assert!(reviewed(&db, &id, None, Some("lane:stale:high")).is_err());
        assert!(reviewed(&db, &id, None, primary).is_ok());
        let mut changed = item();
        changed.id = id.clone();
        changed.revision = 1;
        changed.options.model = Model {
            engine: "harness".into(),
            profile: "shared:main".into(),
            ..Default::default()
        };
        apply(&db, changed).unwrap();
        assert!(reviewed(&db, &id, None, primary).is_err());
        assert!(reviewed(&db, &id, Some("shared:main"), None).is_err());
        db.reviewed_agent_revision = Some(2);
        assert!(reviewed(&db, &id, Some("shared:main"), None).is_ok());
        assert!(reviewed(&db, &id, Some("shared:main"), primary).is_err());
        assert!(reviewed(&db, &id, Some("shared:different"), None).is_err());
    }
    #[test]
    fn backup_order_keeps_worker_out_of_failover_and_never_raises_access() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = EvaDb::open(dir.path().join("eva.db")).unwrap();
        let id = apply(&db, item()).unwrap();
        db.direct_chat = true;
        db.agent = super::super::load(&db, &id).unwrap();
        let mut plan = Plan {
            primary: "primary".into(),
            revision: 1,
            backups: vec![lane("shared:reference"), lane("secondary")],
            worker: Some(lane("quick")),
            relays: Vec::new(),
        };
        let mut main = lane("primary");
        main.read_only = true;
        let mut chosen = vec![main.clone()];
        let purpose = ModelPurpose::Reasoning;
        assert!(plan.bind(&db, &mut chosen, purpose, true).is_err());
        assert!(plan
            .bind(&db, &mut vec![lane("alternate")], purpose, false)
            .is_err());
        assert!(plan
            .bind(&db, &mut vec![main.clone(), lane("extra")], purpose, false)
            .is_err());
        plan.backups[0].purposes = vec![ModelPurpose::FastTool];
        assert!(plan.bind(&db, &mut chosen, purpose, false).is_err());
        plan.backups[0].purposes.clear();
        let worker = plan
            .bind(&db, &mut chosen, purpose, false)
            .unwrap()
            .unwrap();
        assert_eq!(worker.id, "quick");
        assert_eq!(
            chosen.iter().map(|l| l.id.as_str()).collect::<Vec<_>>(),
            ["primary", "shared:reference", "secondary"]
        );
        assert!(chosen.iter().all(|l| l.read_only));
    }
}
