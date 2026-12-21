//! Explicit alternate models for one named agent's direct Native Chat turn.
//! There is no global registration, fuzzy model match, or automatic opt-in.
use super::{AppState, EvaDb, Model, Options};
use crate::{local, model_connections::Bridge};
use eva_router::{Lane, ModelPurpose};
use std::collections::BTreeSet;

const REFRESH: &str =
    "The agent's model settings changed. Refresh Chat and check the selected models.";
const UNAVAILABLE: &str =
    "A selected backup or worker model is unavailable. Check this agent’s models in Agents.";

impl Model {
    fn native_id(&self) -> Option<&str> {
        if self.engine != "harness" {
            return None;
        }
        if self.profile.is_empty() {
            self.model
                .strip_prefix("lane:")
                .filter(|id| !id.is_empty() && !id.contains(':'))
        } else if self.model.is_empty()
            && self.effort.is_empty()
            && (self.profile.starts_with("shared:")
                || crate::model_connections::managed_id(&self.profile))
        {
            Some(&self.profile)
        } else {
            None
        }
    }

    fn selector(&self) -> String {
        if self.effort.is_empty() {
            self.model.clone()
        } else {
            format!("{}:{}", self.model, self.effort)
        }
    }
}

impl super::Preferences {
    pub(crate) fn context_window(&self) -> Option<(String, usize)> {
        let n = self.options.context_window;
        (!self.archived && n > 0)
            .then(|| self.options.model.native_id().map(|id| (id.to_owned(), n)))
            .flatten()
    }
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
        } else {
            if let Some(b) = self.relays.iter().find(|b| b.id() == id) {
                return Ok(local::bridge_lane(b));
            }
            let manager = st.work_sessions.as_ref().ok_or(UNAVAILABLE)?;
            let bridge = Bridge::native_alternate(manager.accounts.clone(), id)
                .await
                .map_err(|_| UNAVAILABLE)?;
            let lane = local::bridge_lane(&bridge);
            self.relays.push(bridge);
            lane
        };
        if lane.id != id || !lane.enabled {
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
    workers: bool,
) -> Result<Plan, &'static str> {
    let p = reviewed(db, id, profile, selector)?;
    let mut plan = Plan {
        primary: p.options.model.native_id().ok_or(REFRESH)?.to_owned(),
        revision: p.revision,
        backups: Vec::new(),
        worker: None,
        relays: Vec::new(),
    };
    for choice in &p.options.fallbacks {
        let lane = plan.resolve(st, choice).await?;
        plan.backups.push(lane);
    }
    if workers && p.options.worker_model != Model::default() {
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
