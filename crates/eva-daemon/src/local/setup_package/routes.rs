//! Models from the settings file, saved Google models and the models chosen for each agent.
//! A file names them and says what is missing here. It never carries an address, a Google Cloud
//! project, a program or a key, and it never replaces a choice already made on this computer.
use super::*;
use crate::agent_spaces::{ModelChoice, ModelChoices};
use crate::model_catalog::engine_label;
use crate::vertex_accounts::SavedModel;

const VERTEX: &str = "Google Vertex";

/// A model from the settings file, in the order Eva tries them.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Lane {
    id: String,
    label: String,
    kind: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: String,
}

impl Lane {
    fn new(lane: &eva_router::Lane) -> Self {
        let (kind, model) = match &lane.kind {
            eva_router::LaneKind::Vertex { model, .. } => ("vertex", model),
            eva_router::LaneKind::OpenAi { model, .. } => ("openai", model),
            eva_router::LaneKind::Codex { model, .. } => ("codex", model),
            eva_router::LaneKind::ChatGpt { model, .. } => ("chatgpt", model),
            eva_router::LaneKind::Cli { preset, .. } => ("cli", preset),
        };
        Self {
            id: lane.id.clone(),
            label: lane.display_label(&lane.id).to_string(),
            kind: kind.into(),
            model: model.trim().into(),
            effort: lane.limits.thinking_level.trim().into(),
        }
    }

    /// A setup file allows only plain names, and an older Eva refuses the whole file for any other.
    /// A label with other characters is replaced by the lane's ID.
    fn named(db: &EvaDb, lane: &eva_router::Lane) -> Self {
        let mut item = Self::new(lane);
        if !name(db, &item.label) {
            item.label = item.id.clone();
        }
        item
    }

    pub fn valid(&self, db: &EvaDb) -> bool {
        name(db, &self.id)
            && name(db, &self.label)
            && matches!(self.kind.as_str(), "vertex" | "openai" | "codex" | "chatgpt" | "cli")
            && (self.model.is_empty() && matches!(self.kind.as_str(), "codex" | "chatgpt" | "cli") || shared::valid_model(&self.model))
            && clean(db, &self.model)
            && known_effort(&self.effort)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    fn summary(&self) -> String {
        described(&self.label, &self.model, &self.effort)
    }

    fn missing(&self) -> &'static str {
        match self.kind.as_str() {
            "vertex" => "needs your Google Cloud project or API key. Add Google Vertex in Models",
            "openai" => "needs its server address and key. Add it in Models",
            "codex" => "needs Codex, signed in to a ChatGPT plan. Sign in under Models",
            "chatgpt" => "needs your ChatGPT plan. Sign in to ChatGPT in Eva on this computer",
            _ => "needs its command-line program. Add it to eva.toml",
        }
    }

    fn same_model(&self, other: &Self) -> bool {
        (&self.kind, &self.model, &self.effort) == (&other.kind, &other.model, &other.effort)
    }
}

fn known_effort(value: &str) -> bool {
    matches!(value, "" | "auto" | "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max")
}

fn described(first: &str, model: &str, effort: &str) -> String {
    let mut text = first.to_owned();
    if !model.is_empty() {
        text.push_str(&format!(" · {model}"));
    }
    if !matches!(effort, "" | "auto") {
        text.push_str(&format!(" ({effort})"));
    }
    text
}

/// The models Eva tries, the ID of the first one, and how many could not be named. The first one
/// is empty when it could not be named, so the file never claims that another model comes first.
pub(super) fn lanes(db: &EvaDb, cfg: &EvaConfig) -> (Vec<Lane>, String, usize) {
    let all: Vec<_> = cfg.effective_lanes().iter().filter(|l| l.enabled).map(|l| Lane::named(db, l)).collect();
    let first = all.first().filter(|l| l.valid(db)).map(|l| l.id.clone()).unwrap_or_default();
    let count = all.len();
    let kept: Vec<_> = all.into_iter().filter(|l| l.valid(db)).collect();
    let skipped = count - kept.len();
    (kept, first, skipped)
}

/// One model of an agent. An account is a service and a name, never an ID of this computer.
#[derive(Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Route {
    engine: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    account: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    effort: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    sign_in: bool,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Agent {
    agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    main: Option<Route>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    backups: Vec<Route>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    helper: Option<Route>,
}

/// What this computer can match a route against.
pub(super) struct Known<'a> {
    pub accounts: &'a [SharedProviderRecord],
    pub vertex: &'a [(String, SavedModel)],
    pub lanes: &'a [Lane],
}

impl Known<'_> {
    fn route(&self, choice: &ModelChoice) -> Option<Route> {
        if choice.is_default() {
            return None;
        }
        let mut route = Route { engine: choice.engine.clone(), ..Route::default() };
        let vertex = choice.model.strip_prefix("lane:")
            .and_then(|id| self.vertex.iter().find(|(saved, _)| saved == id));
        if let Some((_, saved)) = vertex {
            route.provider = VERTEX.into();
            route.account = saved.location.clone();
            route.model = saved.model.clone();
            // The effort chosen for the agent wins over the one saved with the model.
            route.effort = if choice.effort.is_empty() { &saved.effort } else { &choice.effort }.clone();
        } else if choice.profile.is_empty() {
            route.model = choice.model.clone();
            route.effort = choice.effort.clone();
        } else if let Some(rec) = self.accounts.iter().find(|r| r.connection_id() == choice.profile) {
            route.provider = rec.provider_name().into();
            route.account = rec.account_label(self.accounts).unwrap_or(&rec.label).into();
            route.model = rec.model.clone();
            route.effort = rec.reasoning_effort.clone();
        } else {
            route.sign_in = true;
        }
        Some(route)
    }

    /// The same choice on this computer, or what has to be added first.
    fn resolve(&self, route: &Route) -> Result<ModelChoice, String> {
        let mut choice = ModelChoice { engine: route.engine.clone(), ..ModelChoice::default() };
        if route.sign_in {
            return Err(format!("choose a {} sign-in in Agents", engine_label(&route.engine)));
        }
        if route.provider == VERTEX {
            let (id, _) = self.vertex.iter()
                .find(|(_, m)| m.location == route.account && m.model == route.model && m.effort == route.effort)
                .ok_or_else(|| format!("add {} with Google Vertex in Models first", route.model))?;
            choice.model = format!("lane:{id}");
        } else if !route.account.is_empty() {
            let mut found = self.accounts.iter().filter(|r| {
                r.provider_name() == route.provider
                    && r.account_label(self.accounts).unwrap_or(&r.label) == route.account
                    && r.model == route.model
                    && effort(&r.reasoning_effort) == effort(&route.effort)
            });
            let rec = found.next().filter(|_| found.next().is_none()).ok_or_else(|| {
                format!("add {} on the {} account {} first", route.model, route.provider, route.account)
            })?;
            choice.profile = rec.connection_id();
        } else {
            if let Some(id) = route.model.strip_prefix("lane:") {
                if !self.lanes.iter().any(|l| l.id == id) {
                    return Err(format!("add the model {id} first"));
                }
            }
            choice.model = route.model.clone();
            choice.effort = route.effort.clone();
        }
        Ok(choice)
    }
}

fn effort(value: &str) -> &str {
    if value.is_empty() { "auto" } else { value }
}

impl Route {
    fn valid(&self, db: &EvaDb) -> bool {
        crate::config::ChatEngine::parse(&self.engine).is_some_and(|e| e.as_str() == self.engine)
            && self.provider.is_empty() == self.account.is_empty()
            && (self.provider.is_empty() || name(db, &self.provider) && name(db, &self.account))
            && self.model.len() <= 192
            && clean(db, &self.model)
            && !self.model.contains("//")
            && !self.model.chars().any(|c| c.is_control())
            && known_effort(&self.effort)
    }

    fn summary(&self) -> String {
        let first = match (self.sign_in, self.account.is_empty()) {
            (true, _) => format!("{} sign-in", engine_label(&self.engine)),
            (_, true) => engine_label(&self.engine).to_owned(),
            _ => format!("{} · {}", engine_label(&self.engine), self.account),
        };
        described(&first, self.model.strip_prefix("lane:").unwrap_or(&self.model), &self.effort)
    }
}

impl Agent {
    pub fn valid(&self, db: &EvaDb) -> bool {
        name(db, &self.agent)
            && self.backups.len() <= 3
            && self.routes().next().is_some()
            && self.routes().all(|r| r.valid(db))
    }

    fn routes(&self) -> impl Iterator<Item = &Route> {
        self.main.iter().chain(&self.backups).chain(&self.helper)
    }

    fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(main) = &self.main {
            parts.push(main.summary());
        }
        parts.extend(self.backups.iter().map(|r| format!("backup {}", r.summary())));
        if let Some(helper) = &self.helper {
            parts.push(format!("helpers {}", helper.summary()));
        }
        parts.join(", ")
    }

    fn resolve(&self, known: &Known<'_>) -> Result<ModelChoices, String> {
        let one = |route: &Option<Route>| route.as_ref()
            .map_or(Ok(ModelChoice::default()), |r| known.resolve(r));
        Ok(ModelChoices {
            main: one(&self.main)?,
            backups: self.backups.iter().map(|r| known.resolve(r)).collect::<Result<_, _>>()?,
            helper: one(&self.helper)?,
        })
    }
}

fn described_agent(known: &Known<'_>, agent: &str, choices: &ModelChoices) -> Agent {
    Agent {
        agent: agent.to_owned(),
        main: known.route(&choices.main),
        backups: choices.backups.iter().filter_map(|c| known.route(c)).collect(),
        helper: known.route(&choices.helper),
    }
}

/// Agents with models of their own. The rest follow the defaults and need no entry.
pub(super) fn agents(
    db: &EvaDb,
    conn: &Connection,
    known: &Known<'_>,
) -> Result<(Vec<Agent>, usize), LocalError> {
    let all: Vec<_> = crate::agent_spaces::model_choices(conn)
        .map_err(LocalError::Conflict)?
        .into_iter()
        .filter(|a| !a.choices.is_default())
        .collect();
    let count = all.len();
    let kept: Vec<_> = all
        .iter()
        .map(|a| described_agent(known, &a.name, &a.choices))
        .filter(|a| a.valid(db))
        .collect();
    let skipped = count - kept.len();
    Ok((kept, skipped))
}

pub(super) fn vertex(conn: &Connection) -> Result<Vec<(String, SavedModel)>, LocalError> {
    crate::vertex_accounts::saved_models(conn).map_err(|e| LocalError::Conflict(e.into()))
}

/// List the models that need an address, a project or a program on this computer.
pub(super) fn plan_models(
    tx: &Transaction<'_>,
    package: &Package,
    local: &Package,
    plan: &mut Plan,
) -> Result<(), LocalError> {
    for lane in &package.lanes {
        let row = format!("Model · {}", lane.summary());
        if local.lanes.iter().any(|l| l.same_model(lane)) {
            plan.keep.push(row);
        } else {
            plan.reconnect.push(format!("{row} · {}", lane.missing()));
        }
    }
    let saved = vertex(tx)?;
    for model in &package.vertex_models {
        let place = format!("{VERTEX} · {}", model.location);
        let row = described(&place, &model.model, &model.effort);
        if saved.iter().any(|(_, m)| m == model) {
            plan.keep.push(row);
        } else {
            plan.reconnect.push(format!("{row} · needs your Google Cloud project or API key. Add it in Models"));
        }
    }
    if !package.chat_engine.is_empty() {
        let row = format!("Chat agent · {}", engine_label(&package.chat_engine));
        if package.chat_engine == local.chat_engine {
            plan.keep.push(row);
        } else {
            plan.reconnect.push(format!(
                "{row} · this computer uses {}. Change it in Settings",
                engine_label(&local.chat_engine)
            ));
        }
    }
    if !package.native_default.is_empty() {
        let label = package.lanes.iter()
            .find(|l| l.id == package.native_default)
            .map_or(package.native_default.as_str(), |l| &l.label);
        let row = format!("Eva Native answers first with {label}");
        if package.native_default == local.native_default {
            plan.keep.push(row);
        } else {
            plan.reconnect.push(format!("{row} · choose it in Models"));
        }
    }
    Ok(())
}

/// Give an agent its models only when it exists here, has none of its own, and each one works.
pub(super) fn plan_agents(
    db: &EvaDb,
    tx: &Transaction<'_>,
    package: &Package,
    local: &Package,
    accounts: &[SharedProviderRecord],
    plan: &mut Plan,
    apply: bool,
) -> Result<(), LocalError> {
    if package.agent_routes.is_empty() {
        return Ok(());
    }
    let saved = vertex(tx)?;
    let known = Known { accounts, vertex: &saved, lanes: &local.lanes };
    let agents = crate::agent_spaces::model_choices(tx).map_err(LocalError::Conflict)?;
    let mut seen = BTreeSet::new();
    for item in &package.agent_routes {
        if !seen.insert(item.agent.to_lowercase()) {
            return Err(invalid());
        }
        let row = format!("Agent · {} · {}", item.agent, item.summary());
        let Some(here) = agents.iter().find(|a| a.name.to_lowercase() == item.agent.to_lowercase()) else {
            plan.reconnect.push(format!("{row} · create this agent in Agents first"));
            continue;
        };
        let current = described_agent(&known, &item.agent, &here.choices);
        if &current == item {
            plan.keep.push(row);
        } else if !here.choices.is_default() {
            plan.reconnect.push(format!("{row} · this agent already has other models"));
        } else {
            match item.resolve(&known) {
                Err(missing) => plan.reconnect.push(format!("{row} · {missing}")),
                Ok(choices) => {
                    if let Err(problem) = crate::agent_spaces::check_models(db, &choices) {
                        plan.reconnect.push(format!("{row} · {problem}"));
                        continue;
                    }
                    plan.targets.push(here.id.clone());
                    plan.add.push(row);
                    if apply {
                        crate::agent_spaces::set_models(tx, &here.id, choices)
                            .map_err(LocalError::Conflict)?;
                    }
                }
            }
        }
    }
    Ok(())
}
